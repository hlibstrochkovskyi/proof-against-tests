use proptest::prelude::*;
use solution::Machine;

const NUM_WORDS: usize = 8;
const MAX_THREADS: usize = 8;
const MAX_SOLO_STEPS: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LockKind {
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReqKind {
    LockRead,
    UnlockRead,
    LockWrite,
    UnlockWrite,
}

impl ReqKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::LockRead => "lock_read",
            Self::UnlockRead => "unlock_read",
            Self::LockWrite => "lock_write",
            Self::UnlockWrite => "unlock_write",
        }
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ParsedOp {
    Load(usize),
    Store(usize, u32),
    Cas(usize, u32, u32),
    Add(usize, u32),
    Wait(usize, u32),
    Wake(usize, u32),
    Done,
}

fn parse_op(line: &str) -> ParsedOp {
    let mut parts = line.split(' ');
    let op = parts.next().expect("empty op");
    match op {
        "load" => {
            let w = parts.next().expect("word").parse::<usize>().expect("u");
            assert!(w < NUM_WORDS);
            assert!(parts.next().is_none());
            ParsedOp::Load(w)
        }
        "store" => {
            let w = parts.next().expect("word").parse::<usize>().expect("u");
            let v = parts.next().expect("val").parse::<u32>().expect("u32");
            assert!(w < NUM_WORDS);
            assert!(parts.next().is_none());
            ParsedOp::Store(w, v)
        }
        "cas" => {
            let w = parts.next().expect("word").parse::<usize>().expect("u");
            let old = parts.next().expect("old").parse::<u32>().expect("u32");
            let new = parts.next().expect("new").parse::<u32>().expect("u32");
            assert!(w < NUM_WORDS);
            assert!(parts.next().is_none());
            ParsedOp::Cas(w, old, new)
        }
        "add" => {
            let w = parts.next().expect("word").parse::<usize>().expect("u");
            let d = parts.next().expect("delta").parse::<u32>().expect("u32");
            assert!(w < NUM_WORDS);
            assert!(parts.next().is_none());
            ParsedOp::Add(w, d)
        }
        "wait" => {
            let w = parts.next().expect("word").parse::<usize>().expect("u");
            let v = parts.next().expect("val").parse::<u32>().expect("u32");
            assert!(w < NUM_WORDS);
            assert!(parts.next().is_none());
            ParsedOp::Wait(w, v)
        }
        "wake" => {
            let w = parts.next().expect("word").parse::<usize>().expect("u");
            let n = parts.next().expect("count").parse::<u32>().expect("u32");
            assert!(w < NUM_WORDS);
            assert!(parts.next().is_none());
            ParsedOp::Wake(w, n)
        }
        "done" => {
            assert!(parts.next().is_none());
            ParsedOp::Done
        }
        other => panic!("unexpected op: {other}"),
    }
}

trait ThreadImpl {
    fn answer(&mut self, line: &str) -> String;
}

impl ThreadImpl for Machine {
    fn answer(&mut self, line: &str) -> String {
        Self::answer(self, line)
    }
}

struct ThreadState<T: ThreadImpl> {
    machine: T,
    held: Option<LockKind>,
    active: Option<ReqKind>,
    pending_input: Option<String>,
    sleeping_on: Option<usize>,
    r4_writer_gen: Option<u64>,
    r6_quiet: bool,
    solo_steps: usize,
}

impl<T: ThreadImpl> ThreadState<T> {
    fn new(machine: T) -> Self {
        Self {
            machine,
            held: None,
            active: None,
            pending_input: None,
            sleeping_on: None,
            r4_writer_gen: None,
            r6_quiet: false,
            solo_steps: 0,
        }
    }

    fn is_awake_and_busy(&self) -> bool {
        self.active.is_some() && self.sleeping_on.is_none()
    }
}

#[derive(Clone, Copy, Debug)]
enum Action {
    StartRead(usize),
    StartWrite(usize),
    StartUnlock(usize),
    Step(usize, usize),
    SpuriousWake(usize),
}

struct World<T: ThreadImpl> {
    words: [u32; NUM_WORDS],
    threads: Vec<ThreadState<T>>,
    writer_acquires: u64,
    last_stepped: Option<usize>,
    violation: Option<Rule>,
}

impl<T: ThreadImpl> World<T> {
    fn new(n_threads: usize, mut make: impl FnMut() -> T) -> Self {
        assert!((1..=MAX_THREADS).contains(&n_threads));
        let threads = (0..n_threads).map(|_| ThreadState::new(make())).collect();
        Self {
            words: [0; NUM_WORDS],
            threads,
            writer_acquires: 0,
            last_stepped: None,
            violation: None,
        }
    }

    fn record_violation(&mut self, rule: Rule) {
        if self.violation.is_none() {
            self.violation = Some(rule);
        }
    }

    fn check_r1(&mut self) {
        let mut readers = 0usize;
        let mut writers = 0usize;
        for t in &self.threads {
            match t.held {
                Some(LockKind::Read) => readers += 1,
                Some(LockKind::Write) => writers += 1,
                None => {}
            }
        }
        if writers > 1 || (writers == 1 && readers > 0) {
            self.record_violation(Rule::R1);
        }
    }

    fn check_r2(&mut self) {
        let any_awake_busy = self.threads.iter().any(ThreadState::is_awake_and_busy);
        let any_held = self.threads.iter().any(|t| t.held.is_some());
        let any_asleep = self.threads.iter().any(|t| t.sleeping_on.is_some());
        if !any_awake_busy && !any_held && any_asleep {
            self.record_violation(Rule::R2);
        }
    }

    fn any_other_active_or_holding(&self, tid: usize) -> bool {
        self.threads
            .iter()
            .enumerate()
            .any(|(i, t)| i != tid && (t.active.is_some() || t.held.is_some()))
    }

    fn any_writer_sleeping(&self) -> bool {
        self.threads
            .iter()
            .any(|t| t.active == Some(ReqKind::LockWrite) && t.sleeping_on.is_some())
    }

    fn any_writer_active_or_holding(&self) -> bool {
        self.threads
            .iter()
            .any(|t| t.active == Some(ReqKind::LockWrite) || t.held == Some(LockKind::Write))
    }

    fn start_request(&mut self, tid: usize, req: ReqKind) {
        if self.threads[tid].active.is_some() {
            return;
        }
        match req {
            ReqKind::LockRead | ReqKind::LockWrite => {
                if self.threads[tid].held.is_some() {
                    return;
                }
            }
            ReqKind::UnlockRead => {
                if self.threads[tid].held != Some(LockKind::Read) {
                    return;
                }
                self.threads[tid].held = None;
            }
            ReqKind::UnlockWrite => {
                if self.threads[tid].held != Some(LockKind::Write) {
                    return;
                }
                self.threads[tid].held = None;
            }
        }

        let quiet = !self.any_other_active_or_holding(tid);
        for (i, t) in self.threads.iter_mut().enumerate() {
            if i != tid {
                t.r6_quiet = false;
            }
        }

        let r4_gen = if req == ReqKind::LockRead && self.any_writer_sleeping() {
            Some(self.writer_acquires)
        } else {
            None
        };

        let t = &mut self.threads[tid];
        t.active = Some(req);
        t.pending_input = Some(req.as_str().to_owned());
        t.r4_writer_gen = r4_gen;
        t.r6_quiet = quiet;
        t.solo_steps = 0;

        self.check_r1();
    }

    fn step_thread(&mut self, tid: usize, wake_seed: usize) -> bool {
        if !self.threads[tid].is_awake_and_busy() {
            return false;
        }

        if self.last_stepped == Some(tid) {
            self.threads[tid].solo_steps += 1;
        } else {
            for t in &mut self.threads {
                t.solo_steps = 0;
            }
            self.threads[tid].solo_steps = 1;
            self.last_stepped = Some(tid);
        }

        if self.threads[tid].solo_steps > MAX_SOLO_STEPS {
            self.record_violation(Rule::R5);
            return false;
        }

        let input = self.threads[tid]
            .pending_input
            .take()
            .expect("busy thread must have pending input");
        let output = self.threads[tid].machine.answer(&input);
        let op = parse_op(&output);

        match op {
            ParsedOp::Load(w) => {
                self.threads[tid].pending_input = Some(self.words[w].to_string());
            }
            ParsedOp::Store(w, v) => {
                self.words[w] = v;
                self.threads[tid].pending_input = Some("ok".to_owned());
            }
            ParsedOp::Cas(w, old, new) => {
                let seen = self.words[w];
                if seen == old {
                    self.words[w] = new;
                }
                self.threads[tid].pending_input = Some(seen.to_string());
            }
            ParsedOp::Add(w, d) => {
                let seen = self.words[w];
                self.words[w] = seen.wrapping_add(d);
                self.threads[tid].pending_input = Some(seen.to_string());
            }
            ParsedOp::Wait(w, v) => {
                if self.threads[tid].r6_quiet {
                    self.record_violation(Rule::R6);
                }
                if self.words[w] == v {
                    self.threads[tid].sleeping_on = Some(w);
                    self.threads[tid].solo_steps = 0;
                } else {
                    self.threads[tid].pending_input = Some("stale".to_owned());
                }
            }
            ParsedOp::Wake(w, n) => {
                if self.threads[tid].r6_quiet {
                    self.record_violation(Rule::R6);
                }
                let mut sleepers: Vec<usize> = self
                    .threads
                    .iter()
                    .enumerate()
                    .filter_map(|(i, t)| (t.sleeping_on == Some(w)).then_some(i))
                    .collect();
                let mut woken = 0u32;
                while woken < n && !sleepers.is_empty() {
                    let pick = wake_seed % sleepers.len();
                    let target = sleepers.remove(pick);
                    self.threads[target].sleeping_on = None;
                    self.threads[target].pending_input = Some("woke".to_owned());
                    woken += 1;
                }
                self.threads[tid].pending_input = Some(woken.to_string());
            }
            ParsedOp::Done => {
                let req = self.threads[tid].active.take().expect("active request");
                self.threads[tid].r6_quiet = false;
                self.threads[tid].solo_steps = 0;
                match req {
                    ReqKind::LockRead => {
                        self.threads[tid].held = Some(LockKind::Read);
                        if let Some(gen_at_start) = self.threads[tid].r4_writer_gen.take()
                            && self.writer_acquires <= gen_at_start
                        {
                            self.record_violation(Rule::R4);
                        }
                    }
                    ReqKind::LockWrite => {
                        self.threads[tid].held = Some(LockKind::Write);
                        self.writer_acquires += 1;
                    }
                    ReqKind::UnlockRead | ReqKind::UnlockWrite => {}
                }
                self.check_r1();
            }
        }

        self.check_r2();
        true
    }

    fn spurious_wake(&mut self, tid: usize) {
        if self.threads[tid].sleeping_on.is_some() {
            self.threads[tid].sleeping_on = None;
            self.threads[tid].pending_input = Some("woke".to_owned());
        }
    }

    fn apply(&mut self, action: Action) {
        let n = self.threads.len();
        match action {
            Action::StartRead(i) => self.start_request(i % n, ReqKind::LockRead),
            Action::StartWrite(i) => self.start_request(i % n, ReqKind::LockWrite),
            Action::StartUnlock(i) => {
                let tid = i % n;
                match self.threads[tid].held {
                    Some(LockKind::Read) => self.start_request(tid, ReqKind::UnlockRead),
                    Some(LockKind::Write) => self.start_request(tid, ReqKind::UnlockWrite),
                    None => {}
                }
            }
            Action::Step(i, seed) => {
                let _ = self.step_thread(i % n, seed);
            }
            Action::SpuriousWake(i) => self.spurious_wake(i % n),
        }
    }

    fn drain_all(&mut self) {
        for _ in 0..500 {
            if self.violation.is_some() {
                return;
            }
            let mut progressed = false;
            for tid in 0..self.threads.len() {
                if self.threads[tid].is_awake_and_busy() {
                    self.step_thread(tid, tid);
                    progressed = true;
                }
            }
            if !progressed {
                let mut unlocked = false;
                for tid in 0..self.threads.len() {
                    if self.threads[tid].active.is_none() {
                        match self.threads[tid].held {
                            Some(LockKind::Read) => {
                                self.start_request(tid, ReqKind::UnlockRead);
                                unlocked = true;
                            }
                            Some(LockKind::Write) => {
                                self.start_request(tid, ReqKind::UnlockWrite);
                                unlocked = true;
                            }
                            None => {}
                        }
                    }
                }
                if !unlocked {
                    break;
                }
            }
        }
        self.check_r2();
    }

    fn check_r3_solo_read(&mut self, tid: usize) {
        if self.any_writer_active_or_holding() {
            return;
        }
        if self.threads[tid].active.is_some() || self.threads[tid].held.is_some() {
            return;
        }
        self.start_request(tid, ReqKind::LockRead);
        for _ in 0..MAX_SOLO_STEPS {
            if self.threads[tid].active.is_none() {
                return;
            }
            if self.threads[tid].sleeping_on.is_some() {
                self.record_violation(Rule::R3);
                return;
            }
            self.step_thread(tid, 0);
        }
        if self.threads[tid].active.is_some() {
            self.record_violation(Rule::R3);
        }
    }
}

fn actions_strategy() -> impl Strategy<Value = Vec<Action>> {
    let action = prop_oneof![
        (0..MAX_THREADS).prop_map(Action::StartRead),
        (0..MAX_THREADS).prop_map(Action::StartWrite),
        (0..MAX_THREADS).prop_map(Action::StartUnlock),
        (0..MAX_THREADS, 0..16usize).prop_map(|(i, s)| Action::Step(i, s)),
        (0..MAX_THREADS).prop_map(Action::SpuriousWake),
    ];
    prop::collection::vec(action, 1..150)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn random_schedules_satisfy_all_rules(
        n_threads in 2..=MAX_THREADS,
        actions in actions_strategy(),
    ) {
        let mut world = World::new(n_threads, Machine::new);
        for action in actions {
            world.apply(action);
            prop_assert_eq!(world.violation, None);
        }
        world.drain_all();
        prop_assert_eq!(world.violation, None);
    }

    #[test]
    fn random_reader_sharing_satisfies_r3(
        n_readers in 2..=MAX_THREADS,
        steps in prop::collection::vec(0..MAX_THREADS, 1..60),
    ) {
        let mut world = World::new(n_readers, Machine::new);
        for tid in steps {
            let tid = tid % n_readers;
            if world.threads[tid].held == Some(LockKind::Read) {
                world.start_request(tid, ReqKind::UnlockRead);
                while world.threads[tid].is_awake_and_busy() {
                    world.step_thread(tid, 0);
                }
            } else {
                world.check_r3_solo_read(tid);
            }
            prop_assert_eq!(world.violation, None);
        }
        world.drain_all();
        prop_assert_eq!(world.violation, None);
    }
}

struct BuggyNoExclusion;
impl ThreadImpl for BuggyNoExclusion {
    fn answer(&mut self, _line: &str) -> String {
        "done".to_owned()
    }
}

struct BuggyNoWake {
    inner: Machine,
}
impl BuggyNoWake {
    fn new() -> Self {
        Self {
            inner: Machine::new(),
        }
    }
}
impl ThreadImpl for BuggyNoWake {
    fn answer(&mut self, line: &str) -> String {
        let out = self.inner.answer(line);
        if out.starts_with("wake ") {
            "load 0".to_owned()
        } else {
            out
        }
    }
}

struct BuggyExclusiveReads {
    inner: Machine,
}
impl BuggyExclusiveReads {
    fn new() -> Self {
        Self {
            inner: Machine::new(),
        }
    }
}
impl ThreadImpl for BuggyExclusiveReads {
    fn answer(&mut self, line: &str) -> String {
        let mapped = match line {
            "lock_read" => "lock_write",
            "unlock_read" => "unlock_write",
            other => other,
        };
        self.inner.answer(mapped)
    }
}

struct BuggyReaderPreference {
    phase: u8,
}
impl BuggyReaderPreference {
    fn new() -> Self {
        Self { phase: 0 }
    }
}
impl ThreadImpl for BuggyReaderPreference {
    fn answer(&mut self, line: &str) -> String {
        match self.phase {
            0 => match line {
                "lock_read" => {
                    self.phase = 1;
                    "add 0 1".to_owned()
                }
                "unlock_read" => {
                    self.phase = 2;
                    "add 0 4294967295".to_owned()
                }
                "lock_write" => {
                    self.phase = 3;
                    "load 0".to_owned()
                }
                _ => "done".to_owned(),
            },
            1 | 2 => {
                self.phase = 0;
                "done".to_owned()
            }
            3 => {
                let v = line.parse::<u32>().unwrap_or(0);
                if v == 0 {
                    self.phase = 0;
                    "done".to_owned()
                } else {
                    self.phase = 4;
                    format!("wait 0 {v}")
                }
            }
            _ => {
                self.phase = 3;
                "load 0".to_owned()
            }
        }
    }
}

struct BuggyBusyWait;
impl ThreadImpl for BuggyBusyWait {
    fn answer(&mut self, _line: &str) -> String {
        "load 0".to_owned()
    }
}

struct BuggyNoisyWake {
    phase: u8,
}
impl BuggyNoisyWake {
    fn new() -> Self {
        Self { phase: 0 }
    }
}
impl ThreadImpl for BuggyNoisyWake {
    fn answer(&mut self, line: &str) -> String {
        if self.phase == 0 {
            if line == "unlock_write" {
                self.phase = 1;
                "wake 1 1".to_owned()
            } else {
                "done".to_owned()
            }
        } else {
            self.phase = 0;
            "done".to_owned()
        }
    }
}

#[test]
fn check_catches_r1_violation() {
    let mut world = World::new(2, || BuggyNoExclusion);
    world.start_request(0, ReqKind::LockWrite);
    world.step_thread(0, 0);
    world.start_request(1, ReqKind::LockRead);
    world.step_thread(1, 0);
    assert_eq!(world.violation, Some(Rule::R1));
}

#[test]
fn check_catches_r2_violation() {
    let mut world = World::new(2, BuggyNoWake::new);
    world.start_request(0, ReqKind::LockWrite);
    while world.threads[0].is_awake_and_busy() {
        world.step_thread(0, 0);
    }
    world.start_request(1, ReqKind::LockWrite);
    while world.threads[1].is_awake_and_busy() {
        world.step_thread(1, 0);
    }
    world.start_request(0, ReqKind::UnlockWrite);
    while world.threads[0].is_awake_and_busy() {
        world.step_thread(0, 0);
    }
    assert_eq!(world.violation, Some(Rule::R2));
}

#[test]
fn check_catches_r3_violation() {
    let mut world = World::new(2, BuggyExclusiveReads::new);
    world.check_r3_solo_read(0);
    assert_eq!(world.violation, None);
    world.check_r3_solo_read(1);
    assert_eq!(world.violation, Some(Rule::R3));
}

#[test]
fn check_catches_r4_violation() {
    let mut world = World::new(3, BuggyReaderPreference::new);
    world.start_request(0, ReqKind::LockRead);
    while world.threads[0].is_awake_and_busy() {
        world.step_thread(0, 0);
    }
    world.start_request(1, ReqKind::LockWrite);
    while world.threads[1].is_awake_and_busy() {
        world.step_thread(1, 0);
    }
    world.start_request(2, ReqKind::LockRead);
    while world.threads[2].is_awake_and_busy() {
        world.step_thread(2, 0);
    }
    assert_eq!(world.violation, Some(Rule::R4));
}

#[test]
fn check_catches_r5_violation() {
    let mut world = World::new(1, || BuggyBusyWait);
    world.start_request(0, ReqKind::LockRead);
    for _ in 0..=MAX_SOLO_STEPS {
        world.step_thread(0, 0);
    }
    assert_eq!(world.violation, Some(Rule::R5));
}

#[test]
fn check_catches_r6_violation() {
    let mut world = World::new(1, BuggyNoisyWake::new);
    world.start_request(0, ReqKind::LockWrite);
    world.step_thread(0, 0);
    world.start_request(0, ReqKind::UnlockWrite);
    world.step_thread(0, 0);
    assert_eq!(world.violation, Some(Rule::R6));
}
