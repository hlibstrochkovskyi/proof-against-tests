use std::collections::BTreeMap;

use solution::Machine;

use crate::world::{Bounds, Explorer, Program, Request, Rule, Violation, World};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Bug {
    NoWriteMark,
    NoWaitForReads,
    NoRetire,
    NoBirthRecord,
    NoMarkClearing,
    StaleRead,
    DoublePut,
    AppWaits,
    NoPause,
    WaitsForIdle,
}

#[derive(Clone, Hash)]
struct Mutant {
    real: Machine,
    bug: Bug,
    last: String,
    request: String,
    cache: BTreeMap<String, String>,
    stalling: u8,
    repeated: bool,
}

impl Mutant {
    fn new(bug: Bug) -> Self {
        Self {
            real: Machine::new(),
            bug,
            last: String::new(),
            request: String::new(),
            cache: BTreeMap::new(),
            stalling: 0,
            repeated: false,
        }
    }

    fn swallows(&self, output: &str) -> bool {
        let tokens: Vec<&str> = output.split(' ').collect();
        match (self.bug, tokens.as_slice()) {
            (Bug::NoWriteMark, ["store", w, "1"]) | (Bug::NoMarkClearing, ["store", w, "0"]) => {
                (17..=32).contains(&w.parse().unwrap_or(0))
            }
            (Bug::NoRetire, ["store", w, "0"]) | (Bug::NoBirthRecord, ["store", w, "1"]) => {
                (49..=64).contains(&w.parse().unwrap_or(0))
            }
            (Bug::NoPause, ["pause"]) => true,
            _ => false,
        }
    }

    fn corrupt_reply(&self, line: &str) -> String {
        let loaded_hold = self
            .last
            .strip_prefix("load ")
            .and_then(|w| w.parse::<u32>().ok())
            .is_some_and(|w| w < 5);
        let mask = match self.bug {
            Bug::NoWaitForReads => 0x0000_ffff,
            Bug::WaitsForIdle => 0x0001_ffff,
            Bug::NoWriteMark
            | Bug::NoRetire
            | Bug::NoBirthRecord
            | Bug::NoMarkClearing
            | Bug::StaleRead
            | Bug::DoublePut
            | Bug::AppWaits
            | Bug::NoPause => u32::MAX,
        };
        match line.parse::<u32>() {
            Ok(word) if loaded_hold => (word & mask).to_string(),
            Ok(_) | Err(_) => line.to_owned(),
        }
    }
}

impl Program for Mutant {
    fn answer(&mut self, line: &str) -> String {
        if self.stalling > 0 {
            self.stalling -= 1;
            return if self.stalling == 0 {
                "done".to_owned()
            } else {
                "load 0".to_owned()
            };
        }
        if self.bug == Bug::DoublePut && self.last.starts_with("put ") && !self.repeated {
            self.repeated = true;
            return self.last.clone();
        }
        if line.starts_with(|c: char| c.is_ascii_lowercase()) && line != "ok" {
            line.clone_into(&mut self.request);
            self.repeated = false;
        }
        let line = self.corrupt_reply(line);
        let mut output = self.real.answer(&line);
        while self.swallows(&output) {
            output = self.real.answer("ok");
        }
        if self.bug == Bug::AppWaits && output == "done" && self.request.starts_with("write") {
            self.stalling = 50;
            output = "load 0".to_owned();
        }
        if self.bug == Bug::StaleRead
            && self.request.starts_with("read")
            && output.starts_with("done")
        {
            output = self
                .cache
                .entry(self.request.clone())
                .or_insert(output)
                .clone();
        }
        output.clone_into(&mut self.last);
        output
    }
}

fn world(bug: Bug, apps: u8, setup: &[(usize, Request)]) -> World<Mutant> {
    let mutant = Mutant::new(bug);
    let mut world = World::new(&mutant, mutant.clone(), apps, 4);
    for &(t, request) in setup {
        world.run(t, request).unwrap();
    }
    world
}

fn found(result: Result<(), Violation>) -> Rule {
    result.unwrap_err().rule
}

fn search(world: &World<Mutant>, requests: [u8; 3]) -> Result<(), Violation> {
    let bounds = Bounds {
        requests,
        collects: 1,
        fields: 1,
    };
    Explorer::new(bounds).explore(world)
}

fn script(bug: Bug, requests: &[(usize, Request)]) -> Result<(), Violation> {
    let mut world = world(bug, 1, &[]);
    for &(t, request) in requests {
        world.run(t, request)?;
    }
    world.settle()
}

#[test]
fn live_check_catches_a_missing_write_mark() {
    let world = world(Bug::NoWriteMark, 1, &[(0, Request::New)]);
    assert_eq!(found(search(&world, [2, 0, 0])), Rule::R1);
}

#[test]
fn live_check_catches_a_collector_that_ignores_reads() {
    let setup = [
        (0, Request::New),
        (0, Request::Write(1, 0, 2)),
        (0, Request::Drop(2)),
    ];
    let world = world(Bug::NoWaitForReads, 2, &setup);
    assert_eq!(found(search(&world, [1, 1, 0])), Rule::R1);
}

#[test]
fn live_check_catches_a_double_free() {
    let requests = [(0, Request::New), (0, Request::Drop(2))];
    assert_eq!(found(script(Bug::NoRetire, &requests)), Rule::R1);
}

#[test]
fn garbage_check_catches_an_unrecorded_birth() {
    let requests = [(0, Request::New), (0, Request::Drop(2))];
    assert_eq!(found(script(Bug::NoBirthRecord, &requests)), Rule::R2);
}

#[test]
fn garbage_check_catches_marks_that_are_never_cleared() {
    let requests = [
        (0, Request::New),
        (0, Request::Write(1, 0, 2)),
        (0, Request::Write(1, 0, 0)),
        (0, Request::Drop(2)),
    ];
    assert_eq!(found(script(Bug::NoMarkClearing, &requests)), Rule::R2);
}

#[test]
fn field_check_catches_a_stale_read() {
    let requests = [
        (0, Request::Write(1, 0, 1)),
        (0, Request::Read(1, 0)),
        (0, Request::Write(1, 0, 0)),
        (0, Request::Read(1, 0)),
    ];
    assert_eq!(found(script(Bug::StaleRead, &requests)), Rule::R3);
}

#[test]
fn field_check_catches_a_double_write() {
    let requests = [(0, Request::Write(1, 0, 1))];
    assert_eq!(found(script(Bug::DoublePut, &requests)), Rule::R3);
}

#[test]
fn step_check_catches_a_waiting_app() {
    let requests = [(0, Request::Write(1, 0, 1))];
    assert_eq!(found(script(Bug::AppWaits, &requests)), Rule::R4);
}

#[test]
fn pause_check_catches_a_spinning_collector() {
    let mut world = world(Bug::NoPause, 1, &[]);
    world.start(0, Request::Read(1, 0)).unwrap();
    world.step(0, 0).unwrap();
    let collector = world.collector();
    world.start(collector, Request::Collect).unwrap();
    assert_eq!(found(world.finish_request(collector)), Rule::R5);
}

fn busy_reader<P: Program>(mut world: World<P>) -> Result<(), Violation> {
    let collector = world.collector();
    world.start(0, Request::Read(1, 0))?;
    world.step(0, 0)?;
    world.start(collector, Request::Collect)?;
    for _ in 0..4000 {
        if world.is_idle(collector) {
            return Ok(());
        }
        world.step(collector, 0)?;
        for _ in 0..3 {
            if world.is_idle(0) {
                world.start(0, Request::Read(1, 0))?;
            }
            world.step(0, 0)?;
        }
    }
    crate::world::require(false, Rule::R5, "collect takes too long")
}

#[test]
fn length_check_catches_a_collector_that_waits_for_idle_apps() {
    let mutant = world(Bug::WaitsForIdle, 1, &[]);
    assert_eq!(found(busy_reader(mutant)), Rule::R5);
    let real = World::new(&Machine::new(), Machine::new(), 1, 4);
    assert_eq!(busy_reader(real), Ok(()));
}
