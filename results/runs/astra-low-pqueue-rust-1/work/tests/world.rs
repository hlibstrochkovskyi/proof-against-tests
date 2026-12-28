use proptest::prelude::*;
use solution::Machine;
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Call {
    Start,
    Put(u32),
    Take,
}

#[derive(Default)]
struct Thread {
    machine: Machine,
    issued: u8,
    pending: Option<(Call, String)>,
    steps: usize,
    saves: usize,
}

#[derive(Default, Clone)]
struct Word {
    safe: u32,
    dirty: Vec<u32>,
}

impl Word {
    fn read(&self) -> u32 {
        self.dirty.last().copied().unwrap_or(self.safe)
    }
    fn save(&mut self) {
        self.safe = self.read();
        self.dirty.clear();
    }
    fn crash(&mut self, choice: usize) {
        self.safe = self
            .dirty
            .get(choice % (self.dirty.len() + 1))
            .copied()
            .unwrap_or(self.safe);
        self.dirty.clear();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    None,
    WrongTake,
    SkipSave,
    WrongCount,
    Spin,
    Excess,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Failure {
    R1,
    R2,
    R3,
    R4,
    R5,
}
type Check = Result<(), Failure>;

struct Event {
    owner: usize,
    call: Call,
    word: u32,
    answered: bool,
}

struct World {
    memory: Vec<Word>,
    threads: Vec<Thread>,
    history: Vec<Event>,
    fault: Fault,
    previous: Option<usize>,
}

impl World {
    fn new(n: usize, fault: Fault) -> Self {
        Self {
            memory: vec![Word::default(); 1024],
            threads: (0..n).map(|_| Thread::default()).collect(),
            history: vec![],
            fault,
            previous: None,
        }
    }

    fn result(&self, id: usize) -> (usize, u32) {
        let mut fifo = VecDeque::new();
        let mut count = 0;
        let mut last = 0;
        for event in &self.history {
            let value = match event.call {
                Call::Put(v) => {
                    fifo.push_back(v);
                    0
                }
                Call::Take => fifo.pop_front().unwrap_or(0),
                Call::Start => unreachable!(),
            };
            if event.owner == id {
                count += 1;
                last = value;
            }
        }
        (count, last)
    }

    fn crash(&mut self, choices: &[usize]) -> Check {
        for (i, w) in self.memory.iter_mut().enumerate() {
            w.crash(choices.get(i).copied().unwrap_or(1));
        }
        let length = self.memory.iter().take_while(|w| w.read() != 0).count();
        if length > self.history.len()
            || self.history.iter().enumerate().any(|(i, e)| {
                if i < length {
                    self.memory[i].read() != e.word
                } else {
                    e.answered || self.memory[i].read() != 0
                }
            })
        {
            return Err(Failure::R2);
        }
        self.history.truncate(length);
        for event in &mut self.history {
            event.answered = true;
        }
        for t in &mut self.threads {
            *t = Thread {
                issued: t.issued,
                ..Thread::default()
            };
        }
        self.previous = None;
        Ok(())
    }

    fn step(&mut self, id: usize, value: u32) -> Check {
        let n = self.threads.len();
        let t = &mut self.threads[id];
        if self.previous != Some(id) {
            t.steps = 0;
            t.saves = 0;
        }
        self.previous = Some(id);
        let Some((call, line)) = t.pending.take() else {
            t.steps = 0;
            t.saves = 0;
            let (call, input) = if t.machine == Machine::new() {
                (Call::Start, format!("start {id} {n}"))
            } else {
                if t.issued == 40 {
                    return Ok(());
                }
                t.issued += 1;
                if value == 0 {
                    (Call::Take, String::from("take"))
                } else {
                    (Call::Put(value), format!("put {value}"))
                }
            };
            t.pending = Some((call, t.machine.answer(&input)));
            return Ok(());
        };
        let tokens: Vec<_> = line.split(' ').collect();
        if tokens[0] == "ready" || tokens[0] == "done" {
            let (count, last) = self.result(id);
            if call == Call::Start {
                let report = if self.fault == Fault::WrongCount {
                    String::from("ready 99 0")
                } else {
                    line
                };
                if report != format!("ready {count} {last}") {
                    return Err(Failure::R3);
                }
            } else {
                let Some(event) = self.history.iter_mut().rev().find(|e| e.owner == id) else {
                    return Err(Failure::R1);
                };
                if event.answered || event.call != call {
                    return Err(Failure::R1);
                }
                event.answered = true;
                let expected = if call == Call::Take {
                    format!("done {last}")
                } else {
                    String::from("done")
                };
                let report = if self.fault == Fault::WrongTake && call == Call::Take {
                    String::from("done 1000001")
                } else {
                    line
                };
                if report != expected {
                    return Err(Failure::R1);
                }
            }
            return Ok(());
        }
        t.steps += 1;
        if t.steps > 3000 {
            return Err(Failure::R4);
        }
        let index: usize = tokens[1].parse().unwrap();
        let w = &mut self.memory[index];
        let seen = w.read();
        let reply = match tokens[0] {
            "load" => seen.to_string(),
            "cas" => {
                let old: u32 = tokens[2].parse().unwrap();
                let new: u32 = tokens[3].parse().unwrap();
                if old == seen {
                    if index != self.history.len()
                        || call == Call::Start
                        || self.history.iter().any(|e| e.owner == id && !e.answered)
                    {
                        return Err(Failure::R1);
                    }
                    w.dirty.push(new);
                    self.history.push(Event {
                        owner: id,
                        call,
                        word: new,
                        answered: false,
                    });
                }
                seen.to_string()
            }
            "save" => {
                t.saves += 1;
                if call != Call::Start && t.saves > 10 {
                    return Err(Failure::R5);
                }
                if self.fault != Fault::SkipSave {
                    w.save();
                }
                String::from("ok")
            }
            _ => panic!("unexpected operation {line}"),
        };
        let next =
            if self.fault == Fault::Spin || (self.fault == Fault::Excess && tokens[0] == "save") {
                line
            } else {
                t.machine.answer(&reply)
            };
        t.pending = Some((call, next));
        Ok(())
    }

    fn finish(&mut self, id: usize, value: u32) -> Check {
        self.step(id, value)?;
        while self.threads[id].pending.is_some() {
            self.step(id, value)?;
        }
        Ok(())
    }
}

#[derive(Debug)]
enum Action {
    Run(usize, usize, u32),
    Crash(Vec<usize>),
}

fn schedule() -> impl Strategy<Value = Vec<Action>> {
    let run = (
        0..4usize,
        1..14usize,
        prop_oneof![Just(0), Just(1), Just(1_000_000), 1..=1_000_000u32],
    )
        .prop_map(|(id, steps, v)| Action::Run(id, steps, v));
    let crash = prop::collection::vec(0..2usize, 160).prop_map(Action::Crash);
    prop::collection::vec(prop_oneof![24=>run,1=>crash], 1..180)
}

fn simulate(n: usize, actions: Vec<Action>) -> Check {
    let mut world = World::new(n, Fault::None);
    for action in actions {
        match action {
            Action::Run(id, steps, v) => {
                for _ in 0..steps {
                    world.step(id % n, v)?;
                }
            }
            Action::Crash(bits) => world.crash(&bits)?,
        }
    }
    for id in 0..n {
        world.finish(id, 0)?;
    }
    world.crash(&[])?;
    for id in 0..n {
        world.finish(id, 0)?;
        world.finish(id, 0)?;
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]
    #[test]
    fn interleavings(n in 1..=4usize, actions in schedule()){
        prop_assert_eq!(simulate(n,actions),Ok(()));
    }
}

#[test]
fn full_log_and_late_starters() -> Check {
    let mut world = World::new(4, Fault::None);
    for id in 0..4 {
        world.finish(id, 0)?;
        for v in 1..=40 {
            world.finish(id, if id < 2 { v } else { 0 })?;
        }
    }
    assert_eq!(world.history.len(), 160);
    world.crash(&[])?;
    for id in 0..4 {
        world.finish(id, 0)?;
    }
    Ok(())
}

#[test]
fn stopped_publisher() -> Check {
    for loss in [0, 1] {
        let mut world = World::new(2, Fault::None);
        world.finish(0, 0)?;
        for _ in 0..3 {
            world.step(0, 42)?;
        }
        world.finish(1, 0)?;
        world.finish(1, 0)?;
        world.crash(&[loss])?;
        world.finish(0, 0)?;
        world.finish(1, 0)?;
    }
    Ok(())
}

fn exercise(fault: Fault) -> Check {
    let mut world = World::new(1, fault);
    world.finish(0, 0)?;
    world.finish(0, 7)?;
    world.finish(0, 0)?;
    world.crash(&[])
}

#[test]
fn planted_faults() {
    assert_eq!(exercise(Fault::None), Ok(()));
    assert_eq!(exercise(Fault::WrongTake), Err(Failure::R1));
    assert_eq!(exercise(Fault::SkipSave), Err(Failure::R2));
    assert_eq!(exercise(Fault::WrongCount), Err(Failure::R3));
    assert_eq!(exercise(Fault::Spin), Err(Failure::R4));
    assert_eq!(exercise(Fault::Excess), Err(Failure::R5));
}

#[test]
fn crash_at_each_stage_of_take_and_recovery() -> Check {
    for cut in 0..=6 {
        for restart_cut in 0..=6 {
            for loss in [0, 1] {
                let mut world = World::new(2, Fault::None);
                world.finish(0, 0)?;
                world.finish(0, 777)?;
                for _ in 0..cut {
                    world.step(0, 0)?;
                }
                world.crash(&[1, loss])?;
                for _ in 0..restart_cut {
                    world.step(0, 0)?;
                }
                world.crash(&[])?;
                world.finish(1, 0)?;
                world.finish(1, 0)?;
                world.finish(0, 0)?;
            }
        }
    }
    Ok(())
}
