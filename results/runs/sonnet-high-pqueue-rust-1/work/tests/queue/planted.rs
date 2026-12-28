use solution::Machine;

use crate::exhaustive::explore;
use crate::monitor::Req::{Put, Take};
use crate::process::Program;
use crate::random::{SHORT, search};
use crate::world::Rule;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Bug {
    NoSaveOfOwnSlot,
    NoSaveOfEarlierSlot,
    NoSaveOfEmptySlot,
    StoreInsteadOfCas,
    ReadyCountsOneMore,
    GlobalLock,
    SaveAfterEveryLoad,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Stage {
    Plain,
    Locking(String),
    Unlocking(String),
    Saving(String),
    Storing,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Planted {
    inner: Machine,
    bug: Bug,
    stage: Stage,
    asked: String,
    starting: bool,
    claimed: bool,
    empty: Option<String>,
}

const LOCK: &str = "cas 1023 0 1";

impl Planted {
    fn new(bug: Bug) -> Self {
        Self {
            inner: Machine::new(),
            bug,
            stage: Stage::Plain,
            asked: String::new(),
            starting: false,
            claimed: false,
            empty: None,
        }
    }

    fn note(&mut self, line: &str) {
        if line.starts_with("start") || line.starts_with("put") || line == "take" {
            self.starting = line.starts_with("start");
            self.claimed = false;
            self.empty = None;
        } else if self.asked.starts_with("cas") {
            self.claimed = line == "0";
        } else if line == "0"
            && let Some(word) = self.asked.strip_prefix("load ")
        {
            self.empty = Some(word.to_owned());
        }
    }

    fn skips(&self, output: &str) -> bool {
        let Some(word) = output.strip_prefix("save ") else {
            return false;
        };
        match self.bug {
            Bug::NoSaveOfOwnSlot => self.claimed,
            Bug::NoSaveOfEarlierSlot => !self.starting && !self.claimed,
            Bug::NoSaveOfEmptySlot => self.starting && self.empty.as_deref() == Some(word),
            Bug::StoreInsteadOfCas
            | Bug::ReadyCountsOneMore
            | Bug::GlobalLock
            | Bug::SaveAfterEveryLoad => false,
        }
    }

    fn forward(&mut self, line: &str) -> String {
        self.note(line);
        let mut output = self.inner.answer(line);
        while self.skips(&output) {
            output = self.inner.answer("ok");
        }
        self.asked.clone_from(&output);
        output
    }

    fn twist(&mut self, output: String) -> String {
        match self.bug {
            Bug::StoreInsteadOfCas => {
                if let Some(rest) = output.strip_prefix("cas ")
                    && let Some((word, new)) = rest.split_once(" 0 ")
                {
                    self.stage = Stage::Storing;
                    return format!("store {word} {new}");
                }
                output
            }
            Bug::ReadyCountsOneMore => match output.split(' ').collect::<Vec<_>>().as_slice() {
                ["ready", k, r] => format!("ready {} {r}", k.parse::<u32>().unwrap() + 1),
                _ => output,
            },
            Bug::GlobalLock if output.starts_with("done") => {
                self.stage = Stage::Unlocking(output);
                "store 1023 0".to_owned()
            }
            Bug::NoSaveOfOwnSlot
            | Bug::NoSaveOfEarlierSlot
            | Bug::NoSaveOfEmptySlot
            | Bug::GlobalLock
            | Bug::SaveAfterEveryLoad => output,
        }
    }
}

impl Program for Planted {
    fn answer(&mut self, line: &str) -> String {
        let output = match std::mem::replace(&mut self.stage, Stage::Plain) {
            Stage::Plain => {
                if self.bug == Bug::GlobalLock && (line.starts_with("put") || line == "take") {
                    self.stage = Stage::Locking(line.to_owned());
                    return LOCK.to_owned();
                }
                if self.bug == Bug::SaveAfterEveryLoad
                    && let Some(word) = self.asked.strip_prefix("load ")
                {
                    let save = format!("save {word}");
                    self.stage = Stage::Saving(line.to_owned());
                    self.asked.clear();
                    return save;
                }
                self.forward(line)
            }
            Stage::Locking(request) => {
                if line != "0" {
                    self.stage = Stage::Locking(request);
                    return LOCK.to_owned();
                }
                self.forward(&request)
            }
            Stage::Unlocking(done) => return done,
            Stage::Saving(reply) => self.forward(&reply),
            Stage::Storing => self.forward("0"),
        };
        self.twist(output)
    }
}

fn random_tests_catch(bug: Bug, rule: Rule) {
    let found = search(&Planted::new(bug), SHORT, rule);
    assert!(found.is_some(), "{bug:?} did not break {rule:?}");
}

#[test]
fn random_tests_catch_a_wrong_answer_order() {
    random_tests_catch(Bug::StoreInsteadOfCas, Rule::R1);
}

#[test]
fn random_tests_catch_a_returning_ghost() {
    random_tests_catch(Bug::NoSaveOfEmptySlot, Rule::R1);
}

#[test]
fn random_tests_catch_a_lost_own_request() {
    random_tests_catch(Bug::NoSaveOfOwnSlot, Rule::R2);
}

#[test]
fn random_tests_catch_a_hole_in_the_log() {
    random_tests_catch(Bug::NoSaveOfEarlierSlot, Rule::R2);
}

#[test]
fn random_tests_catch_a_dishonest_ready() {
    random_tests_catch(Bug::ReadyCountsOneMore, Rule::R3);
}

#[test]
fn random_tests_catch_blocking() {
    random_tests_catch(Bug::GlobalLock, Rule::R4);
}

#[test]
fn random_tests_catch_too_many_saves() {
    random_tests_catch(Bug::SaveAfterEveryLoad, Rule::R5);
}

#[test]
fn exhaustive_tests_catch_every_planted_bug() {
    let pairs = || vec![vec![Put(1), Take], vec![Put(2), Take]];
    let long = || vec![vec![Take], (1..=12).map(Put).collect()];
    for (bug, rule, scripts, crashes) in [
        (Bug::StoreInsteadOfCas, Rule::R1, pairs(), 0),
        (Bug::NoSaveOfEmptySlot, Rule::R3, pairs(), 2),
        (Bug::NoSaveOfOwnSlot, Rule::R2, pairs(), 1),
        (Bug::NoSaveOfEarlierSlot, Rule::R1, pairs(), 1),
        (Bug::ReadyCountsOneMore, Rule::R3, pairs(), 0),
        (Bug::GlobalLock, Rule::R4, pairs(), 0),
        (Bug::SaveAfterEveryLoad, Rule::R5, long(), 0),
    ] {
        let found = explore(Planted::new(bug), scripts, crashes).map_err(|v| v.rule);
        assert_eq!(found, Err(rule), "{bug:?}");
    }
}
