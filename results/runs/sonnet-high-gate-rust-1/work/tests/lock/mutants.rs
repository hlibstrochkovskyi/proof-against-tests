use solution::Machine;
use solution::state::THREADS;

use crate::explore::explore;
use crate::random::search;
use crate::world::{Program, Rule, World};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Bug {
    PlainStoreInsteadOfCas,
    NeverWakes,
    CancelledThreadNeverWakes,
    GivesUpThoughGranted,
    JoinsAtTheFront,
    ReadersExcludeEachOther,
    SpinsInsteadOfSleeping,
    UnlockAlwaysWakes,
    LosingReleaserStaysSilent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Pretend {
    Nothing,
    Cas(u32),
    Spin,
    ExtraWake,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Race {
    None,
    Pending(u32),
    Lost,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Mutant {
    machine: Machine,
    bug: Bug,
    pretend: Pretend,
    writing: bool,
    unlocking: bool,
    cancelled: bool,
    race: Race,
}

fn number(token: &str) -> u32 {
    token.parse().unwrap()
}

fn move_last_waiter_to_front(old: u32, new: u32) -> u32 {
    let queue = new >> 7;
    let length = |word: u32| (0..6).filter(|k| (word >> (7 + 4 * k)) & 7 != 0).count();
    if length(new) != length(old) + 1 || length(new) < 2 {
        return new;
    }
    let shift = 4 * (length(new) - 1);
    let last = (queue >> shift) & 0xF;
    let rest = queue & ((1 << shift) - 1);
    (new & 0x7F) | (((rest << 4) | last) << 7)
}

impl Program for Mutant {
    fn answer(&mut self, line: &str) -> String {
        match line {
            "lock_write" => {
                self.writing = true;
                self.unlocking = false;
                self.cancelled = false;
            }
            "lock_read" => {
                self.writing = self.bug == Bug::ReadersExcludeEachOther;
                self.unlocking = false;
                self.cancelled = false;
            }
            "unlock" => self.unlocking = true,
            "cancel" => self.cancelled = true,
            _ => {}
        }
        if let (Race::Pending(old), Ok(seen)) = (self.race, line.parse::<u32>()) {
            self.race = if seen == old { Race::None } else { Race::Lost };
        }
        let real = match (std::mem::replace(&mut self.pretend, Pretend::Nothing), line) {
            (Pretend::Cas(old), _) => self.machine.answer(&old.to_string()),
            (Pretend::Spin, _) => self.machine.answer("stale"),
            (Pretend::ExtraWake, _) => return "done".to_owned(),
            (Pretend::Nothing, "lock_read") if self.writing => self.machine.answer("lock_write"),
            (Pretend::Nothing, _) => self.machine.answer(line),
        };
        self.distort(real)
    }
}

impl Mutant {
    fn distort(&mut self, real: String) -> String {
        let tokens: Vec<&str> = real.split(' ').collect();
        match (self.bug, tokens.as_slice()) {
            (Bug::PlainStoreInsteadOfCas, ["cas", "0", old, new]) if self.writing => {
                self.pretend = Pretend::Cas(number(old));
                format!("store 0 {new}")
            }
            (Bug::NeverWakes, ["wake", ..]) => {
                let next = self.machine.answer("0");
                self.distort(next)
            }
            (Bug::CancelledThreadNeverWakes, ["wake", ..]) if self.cancelled => {
                let next = self.machine.answer("0");
                self.distort(next)
            }
            (Bug::GivesUpThoughGranted, ["done"]) if self.cancelled => "gave_up".to_owned(),
            (Bug::JoinsAtTheFront, ["cas", "0", old, new]) if self.writing => {
                format!(
                    "cas 0 {old} {}",
                    move_last_waiter_to_front(number(old), number(new))
                )
            }
            (Bug::SpinsInsteadOfSleeping, ["wait", ..]) => {
                self.pretend = Pretend::Spin;
                "load 0".to_owned()
            }
            (Bug::LosingReleaserStaysSilent, ["cas", "0", old, _]) if self.unlocking => {
                self.race = Race::Pending(number(old));
                real
            }
            (Bug::LosingReleaserStaysSilent, ["wake", ..]) if self.race == Race::Lost => {
                self.machine.answer("0")
            }
            (Bug::UnlockAlwaysWakes, ["done"]) if self.unlocking => {
                self.pretend = Pretend::ExtraWake;
                "wake 0 6".to_owned()
            }
            _ => real,
        }
    }
}

fn mutants(bug: Bug, count: usize, rules: &'static [Rule]) -> World<Mutant> {
    let mutant = Mutant {
        machine: Machine::new(),
        bug,
        pretend: Pretend::Nothing,
        writing: false,
        unlocking: false,
        cancelled: false,
        race: Race::None,
    };
    World::new(vec![mutant; count], rules)
}

fn caught(bug: Bug, rules: &'static [Rule]) {
    let [rule] = rules else {
        panic!("one rule per planted bug");
    };
    match explore(mutants(bug, 3, rules)) {
        Ok(_) => panic!("exhaustive search missed {bug:?}"),
        Err(broken) => assert_eq!(broken.rule, *rule, "{bug:?}: {}", broken.what),
    }
    let report = search(&mutants(bug, THREADS, rules)).expect_err("random search missed it");
    assert!(report.contains(&format!("{rule:?}")), "{report}");
}

#[test]
fn r1_check_catches_a_store_instead_of_cas() {
    caught(Bug::PlainStoreInsteadOfCas, &[Rule::R1]);
}

#[test]
fn r2_check_catches_a_missing_wake() {
    caught(Bug::NeverWakes, &[Rule::R2]);
}

#[test]
fn r2_check_catches_a_missing_wake_after_cancel() {
    caught(Bug::CancelledThreadNeverWakes, &[Rule::R2]);
}

#[test]
fn r2_check_catches_giving_up_a_granted_lock() {
    caught(Bug::GivesUpThoughGranted, &[Rule::R2]);
}

#[test]
fn r3_check_catches_a_writer_joining_at_the_front() {
    caught(Bug::JoinsAtTheFront, &[Rule::R3]);
}

#[test]
fn r4_check_catches_readers_that_exclude_each_other() {
    caught(Bug::ReadersExcludeEachOther, &[Rule::R4]);
}

#[test]
fn r5_check_catches_spinning() {
    caught(Bug::SpinsInsteadOfSleeping, &[Rule::R5]);
}

#[test]
fn r6_check_catches_a_needless_wake() {
    caught(Bug::UnlockAlwaysWakes, &[Rule::R6]);
}

#[test]
fn r4_check_catches_a_releaser_that_leaves_the_wake_to_the_winner() {
    caught(Bug::LosingReleaserStaysSilent, &[Rule::R4]);
}
