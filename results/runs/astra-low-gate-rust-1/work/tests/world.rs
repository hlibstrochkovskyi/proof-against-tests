#![cfg(test)]
use proptest::prelude::*;
use solution::Machine;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Read,
    Write,
}
use Mode::{Read, Write};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Free,
    Held(Mode),
    Seeking(Mode),
    Cancelled(Mode),
    Releasing(Mode),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Turn {
    Idle,
    Operation(String),
    Reply(String),
    Sleeping,
}

#[derive(Clone, Debug)]
struct Actor {
    machine: Machine,
    state: State,
    turn: Turn,
    ahead: [bool; 6],
    solo: bool,
}

#[derive(Clone, Debug)]
struct World {
    actors: [Actor; 6],
    word: u32,
}

#[derive(Debug, PartialEq, Eq)]
enum Rule {
    R1,
    R2,
    R3,
    R4,
    R5,
    R6,
}
type Check = Result<(), Rule>;

impl World {
    fn new() -> Self {
        Self {
            word: 0,
            actors: std::array::from_fn(|i| {
                let mut machine = Machine::new();
                assert_eq!(machine.answer(&format!("thread {}", i + 1)), "done");
                Actor {
                    machine,
                    state: State::Free,
                    turn: Turn::Idle,
                    ahead: [false; 6],
                    solo: false,
                }
            }),
        }
    }

    fn discharge(&mut self, i: usize) {
        for a in &mut self.actors {
            a.ahead[i] = false;
        }
    }

    fn start(&mut self, i: usize, mode: Mode) -> String {
        let solo = self
            .actors
            .iter()
            .enumerate()
            .all(|(j, a)| j == i || a.state == State::Free);
        for a in &mut self.actors {
            a.solo = false;
        }
        self.actors[i].solo = solo;
        match self.actors[i].state {
            State::Free => {
                self.actors[i].ahead = std::array::from_fn(|j| {
                    let a = &self.actors[j];
                    a.turn == Turn::Sleeping && (mode == Write || a.state == State::Seeking(Write))
                });
                self.actors[i].state = State::Seeking(mode);
                match mode {
                    Read => "lock_read",
                    Write => "lock_write",
                }
                .into()
            }
            State::Held(m) => {
                self.actors[i].state = State::Releasing(m);
                "unlock".into()
            }
            State::Cancelled(_) | State::Seeking(_) | State::Releasing(_) => unreachable!(),
        }
    }

    fn output(&mut self, i: usize, line: String) -> Check {
        let a = &mut self.actors[i];
        match line.as_str() {
            "done" => {
                a.state = match a.state {
                    State::Seeking(m) | State::Cancelled(m) => {
                        if a.ahead.contains(&true) {
                            return Err(Rule::R3);
                        }
                        State::Held(m)
                    }
                    State::Releasing(_) => State::Free,
                    State::Held(_) | State::Free => unreachable!(),
                };
                a.turn = Turn::Idle;
                self.discharge(i);
            }
            "gave_up" => {
                assert!(matches!(a.state, State::Cancelled(_)));
                a.state = State::Free;
                a.turn = Turn::Idle;
            }
            _ => {
                if line.starts_with("wait ") {
                    assert!(matches!(a.state, State::Seeking(_)));
                }
                if a.solo && (line.starts_with("wait ") || line.starts_with("wake ")) {
                    return Err(Rule::R6);
                }
                a.turn = Turn::Operation(line);
            }
        }
        self.invariants()
    }

    fn invariants(&self) -> Check {
        if self.actors.iter().any(|a| a.state == State::Held(Write))
            && self
                .actors
                .iter()
                .filter(|a| matches!(a.state, State::Held(_)))
                .count()
                > 1
        {
            return Err(Rule::R1);
        }
        if self
            .actors
            .iter()
            .all(|a| matches!(a.turn, Turn::Idle | Turn::Sleeping))
            && self.actors.iter().any(|a| a.turn == Turn::Sleeping)
            && !self.actors.iter().any(|a| {
                a.turn == Turn::Sleeping
                    && self.actors.iter().any(|b| {
                        b.state == State::Held(Write)
                            || (a.state == State::Seeking(Write) && b.state == State::Held(Read))
                    })
            })
        {
            return Err(Rule::R2);
        }
        Ok(())
    }

    fn memory(&mut self, i: usize, line: &str) {
        let old = self.word;
        self.actors[i].turn = match line.split_whitespace().collect::<Vec<_>>().as_slice() {
            ["load", "0"] => Turn::Reply(old.to_string()),
            ["cas", "0", expected, new] => {
                if old == expected.parse::<u32>().unwrap() {
                    self.word = new.parse().unwrap();
                }
                Turn::Reply(old.to_string())
            }
            ["wait", "0", value] => {
                if old == value.parse::<u32>().unwrap() {
                    Turn::Sleeping
                } else {
                    Turn::Reply("stale".into())
                }
            }
            ["wake", "0", "6"] => {
                let mut count = 0;
                for a in &mut self.actors {
                    if a.turn == Turn::Sleeping {
                        count += 1;
                        a.turn = Turn::Reply("woke".into());
                    }
                }
                Turn::Reply(count.to_string())
            }
            _ => panic!("invalid operation {line}"),
        };
    }

    fn step(&mut self, i: usize, mode: Mode, cancel: bool) -> Check {
        let input = match self.actors[i].turn.clone() {
            Turn::Idle => self.start(i, mode),
            Turn::Operation(line) => {
                self.memory(i, &line);
                return self.invariants();
            }
            Turn::Reply(value) => value,
            Turn::Sleeping => {
                let State::Seeking(m) = self.actors[i].state else {
                    unreachable!()
                };
                if cancel {
                    self.discharge(i);
                    self.actors[i].state = State::Cancelled(m);
                    self.actors[i].turn = Turn::Reply("cancel".into());
                } else {
                    self.actors[i].turn = Turn::Reply("woke".into());
                }
                return self.invariants();
            }
        };
        let line = self.actors[i].machine.answer(&input);
        self.output(i, line)
    }

    fn progress(&self, i: usize) -> Check {
        let a = &self.actors[i];
        if a.state == State::Seeking(Read)
            && a.turn != Turn::Idle
            && self.actors.iter().all(|b| {
                !matches!(
                    b.state,
                    State::Held(Write)
                        | State::Seeking(Write)
                        | State::Cancelled(Write)
                        | State::Releasing(Write)
                )
            })
        {
            return Err(Rule::R4);
        }
        if !matches!(a.turn, Turn::Idle | Turn::Sleeping) {
            return Err(Rule::R5);
        }
        Ok(())
    }

    fn run(&mut self, i: usize, mode: Mode) -> Check {
        for _ in 0..60 {
            self.step(i, mode, false)?;
            if matches!(self.actors[i].turn, Turn::Idle | Turn::Sleeping) {
                break;
            }
        }
        self.progress(i)
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1500))]
    #[test]
    fn schedules(events in prop::collection::vec((0usize..6,any::<bool>(),any::<bool>(),1..12usize),1..160)){
        let mut world=World::new();
        for (i,write,cancel,length) in events{
            let mode=if write{Write}else{Read};
            for _ in 0..length{
                prop_assert_eq!(world.step(i,mode,cancel),Ok(()));
                if matches!(world.actors[i].turn,Turn::Sleeping|Turn::Idle){break}
            }
            for j in 0..6{
                match world.actors[j].turn{
                    Turn::Sleeping=>prop_assert_eq!(world.progress(j),Ok(())),
                    Turn::Idle=>{},
                    Turn::Operation(_)|Turn::Reply(_)=>prop_assert_eq!(world.clone().run(j,Read),Ok(())),
                }
            }
        }
    }
}

#[test]
fn premature_grant() {
    let mut w = World::new();
    w.run(0, Write).unwrap();
    w.step(1, Read, false).unwrap();
    assert_eq!(w.output(1, "done".into()), Err(Rule::R1));
}

#[test]
fn omitted_wake() {
    let mut w = World::new();
    w.run(0, Write).unwrap();
    w.run(1, Read).unwrap();
    for _ in 0..5 {
        w.step(0, Read, false).unwrap();
    }
    assert_eq!(w.actors[0].turn, Turn::Operation("wake 0 6".into()));
    assert_eq!(w.output(0, "done".into()), Err(Rule::R2));
}

#[test]
fn reader_barges_past_sleeping_writer() {
    let mut w = World::new();
    w.run(0, Read).unwrap();
    w.run(1, Write).unwrap();
    w.step(2, Read, false).unwrap();
    assert_eq!(w.output(2, "done".into()), Err(Rule::R3));
}

#[test]
fn reader_waits_for_reader() {
    let mut w = World::new();
    w.run(0, Read).unwrap();
    w.step(1, Read, false).unwrap();
    w.step(2, Read, false).unwrap();
    w.output(1, format!("wait 0 {}", w.word)).unwrap();
    w.step(1, Read, false).unwrap();
    assert_eq!(w.progress(1), Err(Rule::R4));
}

#[test]
fn polling_forever() {
    let mut w = World::new();
    w.run(0, Write).unwrap();
    w.step(1, Write, false).unwrap();
    for _ in 0..60 {
        w.step(1, Write, false).unwrap();
        w.output(1, "load 0".into()).unwrap();
    }
    assert_eq!(w.progress(1), Err(Rule::R5));
}

#[test]
fn needless_wake() {
    let mut w = World::new();
    w.run(0, Read).unwrap();
    w.step(0, Read, false).unwrap();
    assert_eq!(w.output(0, "wake 0 6".into()), Err(Rule::R6));
}

#[test]
fn cancellation_opens_reader_group() {
    let mut w = World::new();
    for (i, m) in [Read, Read, Write, Read, Read, Write]
        .into_iter()
        .enumerate()
    {
        w.run(i, m).unwrap();
    }
    w.step(2, Read, true).unwrap();
    w.run(2, Read).unwrap();
    assert_eq!(w.actors[2].state, State::Free);
    for i in [4, 3] {
        w.run(i, Read).unwrap();
        assert_eq!(w.actors[i].state, State::Held(Read));
    }
    w.run(5, Read).unwrap();
    assert_eq!(w.actors[5].turn, Turn::Sleeping);
    for i in [1, 4, 0, 3] {
        w.run(i, Read).unwrap();
    }
    w.run(5, Read).unwrap();
    assert_eq!(w.actors[5].state, State::Held(Write));
    w.run(5, Read).unwrap();
    assert_eq!(w.word, 0);
}
