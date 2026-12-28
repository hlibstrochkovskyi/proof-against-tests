use proptest::prelude::*;
use solution::Machine;
use std::collections::{HashSet, VecDeque};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
enum Mode {
    Read,
    Write,
}

impl Mode {
    fn conflicts(self, other: Self) -> bool {
        self == Self::Write || other == Self::Write
    }

    fn request(self) -> &'static str {
        match self {
            Self::Read => "lock_read",
            Self::Write => "lock_write",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
struct Predecessors(u8);

impl Predecessors {
    fn add(&mut self, i: usize) {
        self.0 |= 1 << i;
    }

    fn clear(&mut self, i: usize) {
        self.0 &= !(1 << i);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
enum Job {
    Lock(Mode, Predecessors),
    Cancelled(Mode, Predecessors),
    Unlock(Mode),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
struct Address(usize);

impl Address {
    fn parse(token: &str) -> Self {
        let index = token.parse().unwrap();
        assert!(index < 8);
        Self(index)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
enum Operation {
    Load(Address),
    Store(Address, u32),
    Cas(Address, u32, u32),
    Add(Address, u32),
    Wait(Address, u32),
    Wake(Address, usize),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Output {
    Issue(Operation),
    Done,
    GaveUp,
}

impl Output {
    fn parse(s: &str) -> Self {
        let tokens: Vec<_> = s.split(' ').collect();
        let op = match tokens.as_slice() {
            ["done"] => return Self::Done,
            ["gave_up"] => return Self::GaveUp,
            ["load", w] => Operation::Load(Address::parse(w)),
            ["store", w, v] => Operation::Store(Address::parse(w), v.parse().unwrap()),
            ["cas", w, a, b] => {
                Operation::Cas(Address::parse(w), a.parse().unwrap(), b.parse().unwrap())
            }
            ["add", w, d] => Operation::Add(Address::parse(w), d.parse().unwrap()),
            ["wait", w, v] => Operation::Wait(Address::parse(w), v.parse().unwrap()),
            ["wake", w, n] => Operation::Wake(Address::parse(w), n.parse().unwrap()),
            _ => panic!("invalid output {s:?}"),
        };
        Self::Issue(op)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
enum Stage {
    First(Operation),
    Next(Operation),
    Sleeping(Address),
    Woken,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
enum State {
    #[default]
    Idle,
    Held(Mode),
    Busy(Job, Stage),
}

impl State {
    fn runnable(self) -> bool {
        matches!(
            self,
            Self::Busy(_, Stage::First(_) | Stage::Next(_) | Stage::Woken)
        )
    }

    fn writer_visible(self) -> bool {
        matches!(
            self,
            Self::Held(Mode::Write)
                | Self::Busy(
                    Job::Lock(Mode::Write, _) | Job::Cancelled(Mode::Write, _),
                    _
                )
                | Self::Busy(Job::Unlock(Mode::Write), Stage::First(_))
        )
    }

    fn sleeping_lock(self) -> Option<Mode> {
        if let Self::Busy(Job::Lock(mode, _), Stage::Sleeping(_)) = self {
            Some(mode)
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Rule {
    R1,
    R2,
    R3,
    R4,
    R5,
    R6,
}

type Check = Result<(), Rule>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
enum Fault {
    #[default]
    None,
    UncheckedRead,
    OmitWake,
    BypassQueue,
    SerializeReaders,
    Poll,
    AlwaysWake,
}

impl Fault {
    fn inject(self, job: Job, output: Output, observed: u32) -> Output {
        match (self, job, output) {
            (
                Self::UncheckedRead,
                Job::Lock(Mode::Read, _),
                Output::Issue(Operation::Add(_, _)),
            )
            | (Self::OmitWake, _, Output::Issue(Operation::Wake(_, _)))
            | (Self::BypassQueue, Job::Lock(Mode::Read, _), Output::Issue(Operation::Wait(_, _))) => {
                Output::Done
            }
            (Self::SerializeReaders, Job::Lock(Mode::Read, _), Output::Done) => {
                Output::Issue(Operation::Wait(Address(0), observed))
            }
            (
                Self::Poll,
                Job::Lock(_, _),
                Output::Issue(Operation::Wait(w, _) | Operation::Load(w)),
            ) => Output::Issue(Operation::Load(w)),
            (Self::AlwaysWake, Job::Unlock(_), Output::Done) => {
                Output::Issue(Operation::Wake(Address(0), 6))
            }
            _ => output,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct World<const N: usize> {
    memory: [u32; 8],
    code: [Machine; N],
    states: [State; N],
    fault: Fault,
}

#[derive(Clone, Copy, Debug)]
enum Action {
    Start(Mode),
    Release,
    Run(usize),
    Spurious,
    Cancel,
}

impl<const N: usize> World<N> {
    fn new() -> Self {
        assert!((1..=6).contains(&N));
        Self {
            memory: [0; 8],
            code: std::array::from_fn(|i| {
                let mut machine = Machine::new();
                assert_eq!(machine.answer(&format!("thread {}", i + 1)), "done");
                machine
            }),
            states: [State::Idle; N],
            fault: Fault::None,
        }
    }

    fn exclusion(&self) -> Check {
        let mut holder = None;
        for state in self.states {
            if let State::Held(mode) = state {
                if holder.is_some_and(|other| mode.conflicts(other)) {
                    return Err(Rule::R1);
                }
                holder = Some(mode);
            }
        }
        Ok(())
    }

    fn sleep_reason(&self) -> Check {
        if self.states.into_iter().any(State::runnable) {
            return Ok(());
        }
        let mut sleepers = self
            .states
            .into_iter()
            .filter_map(State::sleeping_lock)
            .peekable();
        if sleepers.peek().is_some()
            && !sleepers.any(|mode| {
                self.states
                    .into_iter()
                    .any(|s| matches!(s, State::Held(other) if mode.conflicts(other)))
            })
        {
            return Err(Rule::R2);
        }
        Ok(())
    }

    fn earlier_sleepers(&self, mode: Mode) -> Predecessors {
        let mut prior = Predecessors::default();
        for (i, state) in self.states.iter().enumerate() {
            if state
                .sleeping_lock()
                .is_some_and(|other| mode.conflicts(other))
            {
                prior.add(i);
            }
        }
        prior
    }

    fn discharge(&mut self, i: usize) {
        for state in &mut self.states {
            if let State::Busy(Job::Lock(_, prior) | Job::Cancelled(_, prior), _) = state {
                prior.clear(i);
            }
        }
    }

    fn first_come(prior: Predecessors) -> Check {
        if prior != Predecessors::default() {
            return Err(Rule::R3);
        }
        Ok(())
    }

    fn readers_share(&self, job: Job, op: Operation) -> Check {
        if matches!(job, Job::Lock(Mode::Read, _))
            && matches!(op, Operation::Wait(_, _))
            && !self.states.into_iter().any(State::writer_visible)
        {
            return Err(Rule::R4);
        }
        Ok(())
    }

    fn quiet(&self, i: usize, op: Operation) -> Check {
        if matches!(op, Operation::Wait(_, _) | Operation::Wake(_, _))
            && self
                .states
                .iter()
                .enumerate()
                .all(|(j, s)| i == j || *s == State::Idle)
        {
            return Err(Rule::R6);
        }
        Ok(())
    }

    fn respond(&mut self, i: usize, job: Job, input: &str, stage: fn(Operation) -> Stage) -> Check {
        let output = Output::parse(&self.code[i].answer(input));
        self.states[i] = match self.fault.inject(job, output, self.memory[0]) {
            Output::Issue(op) => {
                if matches!(op, Operation::Wait(_, _)) {
                    assert!(
                        matches!(job, Job::Lock(_, _)),
                        "wait outside an uncancelled lock"
                    );
                }
                self.readers_share(job, op)?;
                self.quiet(i, op)?;
                State::Busy(job, stage(op))
            }
            Output::Done => match job {
                Job::Unlock(_) => State::Idle,
                Job::Lock(mode, prior) | Job::Cancelled(mode, prior) => {
                    Self::first_come(prior)?;
                    self.discharge(i);
                    State::Held(mode)
                }
            },
            Output::GaveUp => {
                assert!(matches!(job, Job::Cancelled(_, _)));
                State::Idle
            }
        };
        Ok(())
    }

    fn wake(&mut self, address: Address, count: usize, mut choice: usize) -> usize {
        let mut sleepers: Vec<_> = (0..N)
            .filter(|&i| {
                matches!(self.states[i],
            State::Busy(_, Stage::Sleeping(w)) if w == address)
            })
            .collect();
        let n = count.min(sleepers.len());
        for _ in 0..n {
            let selected = choice % sleepers.len();
            choice /= sleepers.len();
            let i = sleepers.swap_remove(selected);
            if let State::Busy(_, stage) = &mut self.states[i] {
                *stage = Stage::Woken;
            }
        }
        n
    }

    fn execute(&mut self, i: usize, job: Job, op: Operation, choice: usize) -> Check {
        let reply = match op {
            Operation::Load(Address(w)) => self.memory[w].to_string(),
            Operation::Store(Address(w), v) => {
                self.memory[w] = v;
                "ok".to_owned()
            }
            Operation::Cas(Address(w), old, new) => {
                let seen = self.memory[w];
                if old == seen {
                    self.memory[w] = new;
                }
                seen.to_string()
            }
            Operation::Add(Address(w), delta) => {
                let old = self.memory[w];
                self.memory[w] = old.wrapping_add(delta);
                old.to_string()
            }
            Operation::Wait(address, value) => {
                if self.memory[address.0] == value {
                    self.states[i] = State::Busy(job, Stage::Sleeping(address));
                    return Ok(());
                }
                "stale".to_owned()
            }
            Operation::Wake(w, count) => self.wake(w, count, choice).to_string(),
        };
        self.respond(i, job, &reply, Stage::Next)
    }

    fn step(&mut self, i: usize, action: Action) -> Check {
        match (self.states[i], action) {
            (State::Idle, Action::Start(mode)) => {
                let task = Job::Lock(mode, self.earlier_sleepers(mode));
                self.respond(i, task, mode.request(), Stage::First)?;
            }
            (State::Held(mode), Action::Release) => {
                self.respond(i, Job::Unlock(mode), "unlock", Stage::First)?;
            }
            (State::Busy(job, Stage::First(op) | Stage::Next(op)), Action::Run(choice)) => {
                self.execute(i, job, op, choice)?;
            }
            (State::Busy(job, Stage::Woken), Action::Run(_))
            | (State::Busy(job, Stage::Sleeping(_)), Action::Spurious) => {
                self.respond(i, job, "woke", Stage::Next)?;
            }
            (State::Busy(Job::Lock(mode, prior), Stage::Sleeping(_)), Action::Cancel) => {
                self.discharge(i);
                self.respond(i, Job::Cancelled(mode, prior), "cancel", Stage::Next)?;
            }
            _ => panic!("invalid schedule {i} {action:?} {:?}", self.states),
        }
        self.exclusion()?;
        self.sleep_reason()
    }

    fn run_alone(&mut self, i: usize) -> Check {
        for _ in 0..60 {
            if !self.states[i].runnable() {
                return Ok(());
            }
            self.step(i, Action::Run(0))?;
        }
        if self.states[i].runnable() {
            return Err(Rule::R5);
        }
        Ok(())
    }

    fn probe(&self, i: usize) -> Check {
        if self.states[i].runnable() {
            let must_read = matches!(self.states[i], State::Busy(Job::Lock(Mode::Read, _), _))
                && !self.states.into_iter().any(State::writer_visible);
            let mut solo = self.clone();
            solo.run_alone(i)?;
            if must_read && solo.states[i] != State::Held(Mode::Read) {
                return Err(Rule::R4);
            }
        }
        Ok(())
    }

    fn complete(&mut self, i: usize, action: Action) -> Check {
        self.step(i, action)?;
        self.run_alone(i)
    }
}

fn explore<const N: usize>() {
    let start = World::<N>::new();
    let mut visited = HashSet::from([start.clone()]);
    let mut pending = VecDeque::from([start]);
    while let Some(world) = pending.pop_front() {
        for (i, state) in world.states.iter().enumerate() {
            world.probe(i).unwrap();
            let actions: &[Action] = match state {
                State::Idle => &[Action::Start(Mode::Read), Action::Start(Mode::Write)],
                State::Held(_) => &[Action::Release],
                State::Busy(_, Stage::Sleeping(_)) => &[Action::Spurious, Action::Cancel],
                State::Busy(_, Stage::First(op) | Stage::Next(op)) => {
                    if let Operation::Wake(_, count) = op {
                        assert!(*count >= N - 1);
                    }
                    &[Action::Run(0)]
                }
                State::Busy(_, Stage::Woken) => &[Action::Run(0)],
            };
            for action in actions {
                let mut next = world.clone();
                next.step(i, *action).unwrap();
                if visited.insert(next.clone()) {
                    pending.push_back(next);
                }
            }
        }
    }
    eprintln!("checked {} states for {N} threads", visited.len());
}

#[test]
fn all_interleavings_with_one_thread() {
    explore::<1>();
}

#[test]
fn all_interleavings_with_two_threads() {
    explore::<2>();
}

#[test]
fn all_interleavings_with_three_threads() {
    explore::<3>();
}

#[derive(Debug, Clone)]
struct Turn {
    thread: usize,
    mode: Mode,
    interrupt: Action,
    steps: usize,
    choice: usize,
}

fn turns() -> impl Strategy<Value = Vec<Turn>> {
    let turn = (
        0..6usize,
        any::<bool>(),
        any::<bool>(),
        1..=6usize,
        0..720usize,
    )
        .prop_map(|(thread, read, cancel, steps, choice)| Turn {
            thread,
            mode: if read { Mode::Read } else { Mode::Write },
            interrupt: if cancel {
                Action::Cancel
            } else {
                Action::Spurious
            },
            steps,
            choice,
        });
    prop::collection::vec(turn, 1..250)
}

fn schedule(turns: &[Turn]) -> Check {
    let mut world = World::<6>::new();
    for turn in turns {
        let i = turn.thread;
        let action = match world.states[i] {
            State::Idle => Action::Start(turn.mode),
            State::Held(_) => Action::Release,
            State::Busy(_, Stage::Sleeping(_)) => turn.interrupt,
            State::Busy(_, Stage::First(_) | Stage::Next(_) | Stage::Woken) => {
                Action::Run(turn.choice)
            }
        };
        world.step(i, action)?;
        for _ in 1..turn.steps {
            if !world.states[i].runnable() {
                break;
            }
            world.step(i, Action::Run(turn.choice))?;
        }
        world.probe(turn.choice % 6)?;
    }
    for i in 0..6 {
        world.probe(i)?;
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]
    #[test]
    fn adversarial_schedules(actions in turns()) {
        prop_assert_eq!(schedule(&actions), Ok(()));
    }
}

fn witness(fault: Fault, script: &[(usize, Action)]) -> Check {
    let mut world = World::<3>::new();
    for (index, &(i, action)) in script.iter().enumerate() {
        if index + 1 == script.len() {
            world.fault = fault;
        }
        world.complete(i, action)?;
    }
    Ok(())
}

fn detects(fault: Fault, rule: Rule, script: &[(usize, Action)]) {
    assert_eq!(witness(Fault::None, script), Ok(()));
    assert_eq!(witness(fault, script), Err(rule));
}

const READ: Action = Action::Start(Mode::Read);
const WRITE: Action = Action::Start(Mode::Write);

#[test]
fn r1_catches_overlapping_holders() {
    detects(Fault::UncheckedRead, Rule::R1, &[(0, WRITE), (1, READ)]);
}

#[test]
fn r2_catches_lost_wake() {
    detects(
        Fault::OmitWake,
        Rule::R2,
        &[(0, WRITE), (1, READ), (0, Action::Release)],
    );
}

#[test]
fn r3_catches_reader_barging_past_sleeping_writer() {
    detects(
        Fault::BypassQueue,
        Rule::R3,
        &[(0, READ), (1, WRITE), (2, READ)],
    );
}

#[test]
fn r4_catches_readers_blocking_each_other() {
    detects(Fault::SerializeReaders, Rule::R4, &[(0, READ), (1, READ)]);
}

#[test]
fn r5_catches_polling() {
    detects(Fault::Poll, Rule::R5, &[(0, READ), (1, WRITE)]);
}

#[test]
fn r6_catches_unconditional_wake() {
    detects(
        Fault::AlwaysWake,
        Rule::R6,
        &[(0, WRITE), (0, Action::Release)],
    );
}

#[test]
fn cancel_after_release_before_wake() {
    let mut world = World::<6>::new();
    world.complete(0, WRITE).unwrap();
    for i in 1..6 {
        world
            .complete(i, if i % 2 == 0 { READ } else { WRITE })
            .unwrap();
    }
    world.step(0, Action::Release).unwrap();
    world.step(0, Action::Run(0)).unwrap();
    world.complete(1, Action::Cancel).unwrap();
    assert_eq!(world.states[1], State::Idle);
    world.run_alone(2).unwrap();
    assert_eq!(world.states[2], State::Held(Mode::Read));
    world.run_alone(0).unwrap();
    world.complete(1, WRITE).unwrap();
    world.run_alone(3).unwrap();
    world.complete(3, Action::Cancel).unwrap();
    world.run_alone(4).unwrap();
    assert_eq!(world.states[4], State::Held(Mode::Read));
    world.complete(2, Action::Release).unwrap();
    world.complete(4, Action::Release).unwrap();
    world.run_alone(5).unwrap();
    assert_eq!(world.states[5], State::Held(Mode::Write));
    world.complete(5, Action::Release).unwrap();
    world.run_alone(1).unwrap();
    assert_eq!(world.states[1], State::Held(Mode::Write));
}

#[test]
fn reader_can_enter_before_releasing_writer_wakes_others() {
    let mut world = World::<3>::new();
    world.complete(0, WRITE).unwrap();
    world.complete(1, READ).unwrap();
    world.step(0, Action::Release).unwrap();
    world.step(0, Action::Run(0)).unwrap();
    world.complete(2, READ).unwrap();
    assert_eq!(world.states[2], State::Held(Mode::Read));
    world.run_alone(0).unwrap();
    world.run_alone(1).unwrap();
    assert_eq!(world.states[1], State::Held(Mode::Read));
}

#[test]
fn all_six_reader_release_orders() {
    for mut order in 0..720 {
        let mut world = World::<6>::new();
        for i in 0..6 {
            world.complete(i, READ).unwrap();
            assert_eq!(world.states[i], State::Held(Mode::Read));
        }
        let mut active: Vec<_> = (0..6).collect();
        while !active.is_empty() {
            let at = order % active.len();
            order /= active.len();
            world
                .complete(active.swap_remove(at), Action::Release)
                .unwrap();
        }
        assert_eq!(world.states, [State::Idle; 6]);
    }
}

fn full_queue(rotation: usize, write_mask: u8, cancelled: u8) {
    let mut world = World::<6>::new();
    let owner = rotation;
    let waiters: Vec<_> = (1..6).map(|offset| (rotation + offset) % 6).collect();
    world.complete(owner, READ).unwrap();
    for (position, &i) in waiters.iter().enumerate() {
        let mode = if write_mask & (1 << position) == 0 {
            READ
        } else {
            WRITE
        };
        world.complete(i, mode).unwrap();
        assert!(world.states[i].sleeping_lock().is_some());
    }
    for (position, &i) in waiters.iter().enumerate().rev() {
        if cancelled & (1 << position) != 0 {
            world.step(i, Action::Cancel).unwrap();
        }
    }
    for &i in &waiters {
        world.run_alone(i).unwrap();
    }
    world.complete(owner, Action::Release).unwrap();
    for (position, &i) in waiters.iter().enumerate() {
        if cancelled & (1 << position) != 0 {
            assert_eq!(world.states[i], State::Idle);
            continue;
        }
        world.run_alone(i).unwrap();
        let mode = if write_mask & (1 << position) == 0 {
            Mode::Read
        } else {
            Mode::Write
        };
        assert_eq!(world.states[i], State::Held(mode));
        world.complete(i, Action::Release).unwrap();
    }
    assert_eq!(world.states, [State::Idle; 6]);
    for i in 0..6 {
        world.complete(i, WRITE).unwrap();
        assert_eq!(world.states[i], State::Held(Mode::Write));
        world.complete(i, Action::Release).unwrap();
    }
}

#[test]
fn cancelling_subsets_of_a_full_queue() {
    for rotation in 0..6 {
        for write_mask in (1..32).step_by(2) {
            for cancelled in 0..32 {
                full_queue(rotation, write_mask, cancelled);
            }
        }
    }
}
