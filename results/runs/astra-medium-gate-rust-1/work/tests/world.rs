use proptest::prelude::*;
use solution::Machine;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Read,
    Write,
}
use Mode::{Read, Write};

impl Mode {
    fn conflicts(self, other: Self) -> bool {
        self == Write || other == Write
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rule {
    R1,
    R2,
    R3,
    R4,
    R5,
    R6,
}
use Rule::{R1, R2, R3, R4, R5, R6};
type Check = Result<(), Rule>;

#[derive(Clone, Copy, Debug)]
enum Request {
    Lock(Mode),
    Cancelled(Mode),
    Unlock(Mode),
}

#[derive(Clone, Copy, Debug)]
enum Op {
    Load(usize),
    Store(usize, u32),
    Add(usize, u32),
    Cas(usize, u32, u32),
    Wait(usize, u32),
    Wake(usize, usize),
}

impl Op {
    fn parse(output: &str) -> Self {
        let mut tokens = output.split(' ');
        let name = tokens.next().unwrap();
        let word = tokens.next().unwrap().parse().unwrap();
        assert!(word < 8);
        let mut value = || tokens.next().unwrap().parse().unwrap();
        let op = match name {
            "load" => Self::Load(word),
            "store" => Self::Store(word, value()),
            "add" => Self::Add(word, value()),
            "cas" => Self::Cas(word, value(), value()),
            "wait" => Self::Wait(word, value()),
            "wake" => Self::Wake(word, tokens.next().unwrap().parse().unwrap()),
            _ => panic!("bad output {output}"),
        };
        assert_eq!(tokens.next(), None);
        op
    }
}

#[derive(Clone, Copy, Debug)]
enum Reply {
    Seen(u32),
    Ok,
    Stale,
    Woke,
    Cancel,
}
impl Reply {
    fn line(self) -> String {
        match self {
            Self::Seen(v) => v.to_string(),
            Self::Ok => "ok".into(),
            Self::Stale => "stale".into(),
            Self::Woke => "woke".into(),
            Self::Cancel => "cancel".into(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Stage {
    Issue(Op),
    Return(Reply),
    Sleeping(usize),
}

#[derive(Clone, Copy, Debug)]
enum Status {
    Free,
    Held(Mode),
    Running(Request, Stage),
}
use Request::{Cancelled, Lock, Unlock};
use Stage::{Issue, Return, Sleeping};
use Status::{Free, Held, Running};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    None,
    GrantConflict,
    SkipWake,
    JumpQueue,
    SerializeReads,
    Spin,
    Noisy,
}

#[derive(Clone, Debug)]
struct World {
    machines: Vec<Machine>,
    status: Vec<Status>,
    memory: [u32; 8],
    predecessors: Vec<Vec<usize>>,
    solo: Option<usize>,
    fault: Fault,
}

impl World {
    fn new(n: usize, fault: Fault) -> Self {
        let machines = (1..=n)
            .map(|id| {
                let mut m = Machine::new();
                assert_eq!(m.answer(&format!("thread {id}")), "done");
                m
            })
            .collect();
        Self {
            machines,
            status: vec![Free; n],
            memory: [0; 8],
            predecessors: vec![vec![]; n],
            solo: None,
            fault,
        }
    }

    fn exclusion(&self) -> Check {
        let mut held = self
            .status
            .iter()
            .filter_map(|s| if let Held(m) = s { Some(*m) } else { None });
        if let Some(first) = held.next()
            && held.any(|other| first.conflicts(other))
        {
            return Err(R1);
        }
        Ok(())
    }

    fn justified_sleep(&self) -> Check {
        let mut any = false;
        for s in &self.status {
            match s {
                Free | Held(_) => (),
                Running(Lock(mode), Sleeping(_)) => {
                    any = true;
                    if self
                        .status
                        .iter()
                        .any(|t| matches!(t,Held(h) if mode.conflicts(*h)))
                    {
                        return Ok(());
                    }
                }
                Running(_, _) => return Ok(()),
            }
        }
        if any { Err(R2) } else { Ok(()) }
    }

    fn forget(&mut self, i: usize) {
        for earlier in &mut self.predecessors {
            earlier.retain(|&id| id != i);
        }
    }

    fn start(&mut self, i: usize, mode: Mode) -> Check {
        let (request, line) = match self.status[i] {
            Free => {
                self.predecessors[i] = self
                    .status
                    .iter()
                    .enumerate()
                    .filter_map(|(id, s)| {
                        matches!(s,Running(Lock(m), Sleeping(_)) if mode.conflicts(*m))
                            .then_some(id)
                    })
                    .collect();
                (
                    Lock(mode),
                    if mode == Read {
                        "lock_read"
                    } else {
                        "lock_write"
                    },
                )
            }
            Held(m) => (Unlock(m), "unlock"),
            Running(_, _) => unreachable!(),
        };
        self.solo = self
            .status
            .iter()
            .enumerate()
            .all(|(j, s)| i == j || matches!(s, Free))
            .then_some(i);
        self.respond(i, request, line)
    }

    fn respond(&mut self, i: usize, request: Request, line: &str) -> Check {
        let actual = if self.fault == Fault::Spin {
            String::from("load 0")
        } else {
            self.machines[i].answer(line)
        };
        let output = match self.fault {
            Fault::GrantConflict if actual.starts_with("wait ") => "done",
            Fault::SkipWake if actual.starts_with("wake ") => "done",
            Fault::JumpQueue if line == "lock_read" && i == 2 => "done",
            Fault::SerializeReads
                if line == "lock_read" && self.status.iter().any(|s| matches!(s, Held(Read))) =>
            {
                self.status[i] = Running(request, Issue(Op::Wait(0, self.memory[0])));
                return Ok(());
            }

            Fault::Noisy => "wake 0 1",
            Fault::None
            | Fault::Spin
            | Fault::GrantConflict
            | Fault::SkipWake
            | Fault::JumpQueue
            | Fault::SerializeReads => &actual,
        };
        self.status[i] = match output {
            "done" => {
                if !self.predecessors[i].is_empty() {
                    return Err(R3);
                }
                self.forget(i);
                match request {
                    Lock(m) | Cancelled(m) => Held(m),
                    Unlock(_) => Free,
                }
            }
            "gave_up" => {
                assert!(matches!(request, Cancelled(_)));
                self.predecessors[i].clear();
                Free
            }
            _ => {
                let op = Op::parse(output);
                if matches!(op, Op::Wait(..)) {
                    assert!(matches!(request, Lock(_)));
                }
                if self.solo == Some(i) && matches!(op, Op::Wake(..) | Op::Wait(..)) {
                    return Err(R6);
                }
                Running(request, Issue(op))
            }
        };
        self.exclusion()?;
        self.justified_sleep()
    }

    fn execute(&mut self, op: Op, choice: usize) -> Stage {
        match op {
            Op::Load(w) => Return(Reply::Seen(self.memory[w])),
            Op::Store(w, v) => {
                self.memory[w] = v;
                Return(Reply::Ok)
            }
            Op::Add(w, d) => {
                let old = self.memory[w];
                self.memory[w] = old.wrapping_add(d);
                Return(Reply::Seen(old))
            }
            Op::Cas(w, old, new) => {
                let seen = self.memory[w];
                if seen == old {
                    self.memory[w] = new;
                }
                Return(Reply::Seen(seen))
            }
            Op::Wait(w, v) if self.memory[w] == v => Sleeping(w),
            Op::Wait(..) => Return(Reply::Stale),
            Op::Wake(w, n) => {
                let mut sleepers: Vec<_> = self
                    .status
                    .iter()
                    .enumerate()
                    .filter_map(|(id, s)| {
                        matches!(s,Running(_,Sleeping(word)) if *word==w).then_some(id)
                    })
                    .collect();
                let mut order = choice;
                let mut count = 0;
                while !sleepers.is_empty() && count < n {
                    let pick = order % sleepers.len();
                    order /= sleepers.len();
                    let id = sleepers.swap_remove(pick);
                    self.resume(id, Reply::Woke);
                    count += 1;
                }
                Return(Reply::Seen(u32::try_from(count).unwrap()))
            }
        }
    }

    fn resume(&mut self, i: usize, reply: Reply) {
        let Running(Lock(m), Sleeping(_)) = self.status[i] else {
            unreachable!()
        };
        self.status[i] = Running(Lock(m), Return(reply));
    }

    fn step(&mut self, i: usize, mode: Mode, choice: usize) -> Check {
        match self.status[i] {
            Free | Held(_) => self.start(i, mode),
            Running(req, Issue(op)) => {
                let next = self.execute(op, choice);
                if matches!((req, next), (Lock(Read), Sleeping(_)))
                    && !self.status.iter().any(|s| {
                        matches!(
                            s,
                            Held(Write)
                                | Running(Lock(Write) | Cancelled(Write), _)
                                | Running(Unlock(Write), Issue(Op::Add(..)))
                        )
                    })
                {
                    return Err(R4);
                }
                self.status[i] = Running(req, next);
                self.justified_sleep()
            }
            Running(req, Return(reply)) => {
                let request = if matches!(reply, Reply::Cancel) {
                    let Lock(m) = req else { unreachable!() };
                    self.forget(i);
                    Cancelled(m)
                } else {
                    req
                };
                self.respond(i, request, &reply.line())
            }
            Running(_, Sleeping(_)) => {
                self.resume(
                    i,
                    if choice.is_multiple_of(2) {
                        Reply::Woke
                    } else {
                        Reply::Cancel
                    },
                );
                Ok(())
            }
        }
    }

    fn runnable(&self, i: usize) -> bool {
        matches!(self.status[i], Running(_, Issue(_) | Return(_)))
    }

    fn run_alone(&mut self, i: usize) -> Check {
        for _ in 0..60 {
            if !self.runnable(i) {
                return Ok(());
            }
            self.step(i, Read, 0)?;
        }
        if self.runnable(i) { Err(R5) } else { Ok(()) }
    }

    fn request(&mut self, i: usize, mode: Mode) -> Check {
        self.start(i, mode)?;
        self.run_alone(i)
    }
}

#[derive(Clone, Copy, Debug)]
struct Turn {
    id: usize,
    mode: Mode,
    steps: usize,
    choice: usize,
}

fn schedule() -> impl Strategy<Value = Vec<Turn>> {
    let turn = (
        0..6usize,
        prop_oneof![Just(Read), Just(Write)],
        1..14usize,
        0..720usize,
    )
        .prop_map(|(id, mode, steps, choice)| Turn {
            id,
            mode,
            steps,
            choice,
        });
    prop::collection::vec(turn, 1..180)
}

fn simulate(turns: &[Turn]) -> Check {
    let mut world = World::new(6, Fault::None);
    for &Turn {
        id,
        mode,
        steps,
        choice,
    } in turns
    {
        for _ in 0..steps {
            world.step(id, mode, choice)?;
            if !world.runnable(id) {
                break;
            }
        }
        for i in 0..6 {
            if world.runnable(i) {
                world.clone().run_alone(i)?;
            }
        }
    }
    for _ in 0..12 {
        for i in 0..6 {
            if matches!(world.status[i], Held(_)) {
                world.request(i, Read)?;
            } else {
                world.run_alone(i)?;
            }
        }
    }
    assert!(world.status.iter().all(|s| matches!(s, Free)));
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1500))]
    #[test]
    fn interleavings(turns in schedule()) {
        prop_assert_eq!(simulate(&turns),Ok(()));
    }
}

fn scenario(fault: Fault, requests: &[(usize, Mode)]) -> Check {
    let mut world = World::new(3, fault);
    for &(i, mode) in requests {
        world.request(i, mode)?;
    }
    Ok(())
}

fn detects(fault: Fault, rule: Rule, requests: &[(usize, Mode)]) {
    assert_eq!(scenario(Fault::None, requests), Ok(()));
    assert_eq!(scenario(fault, requests), Err(rule));
}

#[test]
fn exclusion_catches_double_grant() {
    detects(Fault::GrantConflict, R1, &[(0, Write), (1, Write)]);
}

#[test]
fn sleep_check_catches_lost_wake() {
    detects(Fault::SkipWake, R2, &[(0, Write), (1, Write), (0, Read)]);
}

#[test]
fn priority_catches_barging_reader() {
    detects(Fault::JumpQueue, R3, &[(0, Read), (1, Write), (2, Read)]);
}

#[test]
fn sharing_catches_serial_readers() {
    detects(Fault::SerializeReads, R4, &[(0, Read), (1, Read)]);
}

#[test]
fn progress_catches_spin_loop() {
    detects(Fault::Spin, R5, &[(0, Read)]);
}

#[test]
fn quiet_catches_redundant_wake() {
    detects(Fault::Noisy, R6, &[(0, Write)]);
}

#[test]
fn cancelled_writer_unblocks_readers_before_next_writer() -> Check {
    let mut world = World::new(6, Fault::None);
    for (i, m) in [Read, Write, Read, Read, Write, Read]
        .into_iter()
        .enumerate()
    {
        world.request(i, m)?;
    }
    world.resume(1, Reply::Cancel);
    world.run_alone(1)?;
    for i in (2..6).rev() {
        world.run_alone(i)?;
    }
    assert!(matches!(
        world.status[..],
        [
            Held(Read),
            Free,
            Held(Read),
            Held(Read),
            Running(_, Sleeping(_)),
            Running(_, Sleeping(_))
        ]
    ));
    Ok(())
}

#[test]
fn repeated_solo_requests_are_quiet() -> Check {
    let mut world = World::new(6, Fault::None);
    for i in 0..6 {
        for mode in [Read, Write, Write, Read] {
            world.request(i, mode)?;
            assert!(matches!(world.status[i],Held(m) if m==mode));
            world.request(i, mode)?;
            assert!(matches!(world.status[i], Free));
        }
    }
    Ok(())
}

#[test]
fn readers_finish_while_writer_pauses_after_release_step() -> Check {
    let mut world = World::new(6, Fault::None);
    world.request(0, Write)?;
    world.start(0, Read)?;
    world.step(0, Read, 0)?;
    for i in 1..6 {
        world.request(i, Read)?;
        assert!(matches!(world.status[i], Held(Read)));
    }
    world.run_alone(0)?;
    Ok(())
}

#[test]
fn delayed_wait_observes_release_even_after_missed_wake() -> Check {
    let mut world = World::new(2, Fault::None);
    world.request(0, Read)?;
    world.start(1, Write)?;
    for _ in 0..60 {
        if matches!(world.status[1], Running(_, Issue(Op::Wait(..)))) {
            break;
        }
        world.step(1, Write, 0)?;
    }
    assert!(matches!(world.status[1], Running(_, Issue(Op::Wait(..)))));
    world.request(0, Read)?;
    world.step(1, Write, 0)?;
    assert!(matches!(world.status[1], Running(_, Return(Reply::Stale))));
    world.run_alone(1)?;
    assert!(matches!(world.status[1], Held(Write)));
    Ok(())
}

#[test]
fn cancellation_after_spurious_wake_preserves_other_sleepers() -> Check {
    let mut world = World::new(6, Fault::None);
    for i in 0..6 {
        world.request(i, Write)?;
    }
    for i in [3, 5, 1, 4, 2] {
        world.resume(i, Reply::Woke);
        world.run_alone(i)?;
        world.resume(i, Reply::Cancel);
    }
    for i in 1..6 {
        world.step(i, Read, 0)?;
        world.step(i, Read, 0)?;
    }
    world.request(0, Read)?;
    for i in [4, 2, 1, 5, 3] {
        world.run_alone(i)?;
        assert!(matches!(world.status[i], Free));
    }
    world.request(0, Write)?;
    assert!(matches!(world.status[0], Held(Write)));
    Ok(())
}
