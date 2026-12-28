use std::collections::{HashSet, VecDeque};

use proptest::prelude::*;
use solution::Machine;

const MEM_SIZE: usize = 1024;
const MAX_THREADS: usize = 4;
const MAX_OPS_PER_THREAD: usize = 40;
const MAX_SOLO_STEPS: usize = 3000;
const MAX_SOLO_SAVES: usize = 10;

trait Agent {
    fn create() -> Self;
    fn answer(&mut self, line: &str) -> String;
}

impl Agent for Machine {
    fn create() -> Self {
        Self::new()
    }

    fn answer(&mut self, line: &str) -> String {
        Self::answer(self, line)
    }
}

#[derive(Clone, Debug)]
struct WordState {
    current: u32,
    history: Vec<u32>,
}

impl Default for WordState {
    fn default() -> Self {
        Self {
            current: 0,
            history: vec![0],
        }
    }
}

#[derive(Clone, Debug)]
struct PersistentMemory {
    words: Vec<WordState>,
}

impl PersistentMemory {
    fn new() -> Self {
        Self {
            words: vec![WordState::default(); MEM_SIZE],
        }
    }

    fn exec(&mut self, op_line: &str) -> Option<String> {
        let mut parts = op_line.split(' ');
        match parts.next()? {
            "load" => {
                let w: usize = parts.next()?.parse().ok()?;
                let word = self.words.get(w)?;
                Some(word.current.to_string())
            }
            "store" => {
                let w: usize = parts.next()?.parse().ok()?;
                let v: u32 = parts.next()?.parse().ok()?;
                let word = self.words.get_mut(w)?;
                word.current = v;
                word.history.push(v);
                Some(String::from("ok"))
            }
            "cas" => {
                let w: usize = parts.next()?.parse().ok()?;
                let old: u32 = parts.next()?.parse().ok()?;
                let new: u32 = parts.next()?.parse().ok()?;
                let word = self.words.get_mut(w)?;
                let seen = word.current;
                if seen == old {
                    word.current = new;
                    word.history.push(new);
                }
                Some(seen.to_string())
            }
            "add" => {
                let w: usize = parts.next()?.parse().ok()?;
                let d: u32 = parts.next()?.parse().ok()?;
                let word = self.words.get_mut(w)?;
                let seen = word.current;
                let next = seen.wrapping_add(d);
                word.current = next;
                word.history.push(next);
                Some(seen.to_string())
            }
            "save" => {
                let w: usize = parts.next()?.parse().ok()?;
                let word = self.words.get_mut(w)?;
                let cur = word.current;
                word.history.clear();
                word.history.push(cur);
                Some(String::from("ok"))
            }
            _ => None,
        }
    }

    fn power_loss(&mut self, choices: &[usize]) {
        let mut choice_idx: usize = 0;
        for word in &mut self.words {
            if word.history.len() > 1 {
                let pick = choices.get(choice_idx).copied().unwrap_or(0);
                choice_idx = choice_idx.wrapping_add(1);
                let chosen = word
                    .history
                    .get(pick % word.history.len())
                    .copied()
                    .unwrap_or(0);
                word.current = chosen;
                word.history.clear();
                word.history.push(chosen);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReqKind {
    Put(u32),
    Take,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OpOutcome {
    Put(u32),
    Take(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OpRecord {
    invoke_time: usize,
    return_time: usize,
    outcome: OpOutcome,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ThreadPhase {
    NeedStart,
    Starting,
    Idle,
    InOp { kind: ReqKind, invoke_time: usize },
}

#[derive(Clone, Debug)]
struct ThreadSlot<A: Agent> {
    agent: A,
    phase: ThreadPhase,
    pending_mem_reply: Option<String>,
    committed_count: usize,
    last_result: u32,
    interrupted: Option<(ReqKind, usize)>,
}

impl<A: Agent> ThreadSlot<A> {
    fn new() -> Self {
        Self {
            agent: A::create(),
            phase: ThreadPhase::NeedStart,
            pending_mem_reply: None,
            committed_count: 0,
            last_result: 0,
            interrupted: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Violation {
    R1Linearizability,
    R2LostOperation,
    R3DishonestRestart,
    R4Blocked,
    R5TooManySaves,
    ProtocolError(String),
}

struct World<A: Agent> {
    n_threads: usize,
    mem: PersistentMemory,
    threads: Vec<ThreadSlot<A>>,
    clock: usize,
    next_put_val: u32,
    history: Vec<OpRecord>,
}

impl<A: Agent> World<A> {
    fn new(n_threads: usize) -> Self {
        let mut threads = Vec::with_capacity(n_threads);
        for _ in 0..n_threads {
            threads.push(ThreadSlot::new());
        }
        Self {
            n_threads,
            mem: PersistentMemory::new(),
            threads,
            clock: 0,
            next_put_val: 1,
            history: Vec::new(),
        }
    }

    fn power_loss(&mut self, choices: &[usize]) {
        self.mem.power_loss(choices);
        for slot in &mut self.threads {
            if let ThreadPhase::InOp { kind, invoke_time } = slot.phase {
                slot.interrupted = Some((kind, invoke_time));
            }
            slot.agent = A::create();
            slot.phase = ThreadPhase::NeedStart;
            slot.pending_mem_reply = None;
        }
    }

    fn step_thread(&mut self, tid: usize, want_take: bool) -> Result<bool, Violation> {
        let Some(slot) = self.threads.get_mut(tid) else {
            return Ok(false);
        };
        let input = match slot.phase {
            ThreadPhase::NeedStart => {
                slot.phase = ThreadPhase::Starting;
                format!("start {tid} {}", self.n_threads)
            }
            ThreadPhase::Idle => {
                if slot.committed_count >= MAX_OPS_PER_THREAD {
                    return Ok(false);
                }
                self.clock = self.clock.saturating_add(1);
                let invoke_time = self.clock;
                if want_take {
                    slot.phase = ThreadPhase::InOp {
                        kind: ReqKind::Take,
                        invoke_time,
                    };
                    String::from("take")
                } else {
                    let v = self.next_put_val;
                    self.next_put_val = self.next_put_val.saturating_add(1);
                    slot.phase = ThreadPhase::InOp {
                        kind: ReqKind::Put(v),
                        invoke_time,
                    };
                    format!("put {v}")
                }
            }
            ThreadPhase::Starting | ThreadPhase::InOp { .. } => {
                let Some(reply) = slot.pending_mem_reply.take() else {
                    return Err(Violation::ProtocolError(String::from("missing mem reply")));
                };
                reply
            }
        };

        let out = slot.agent.answer(&input);

        if let Some(rest) = out.strip_prefix("ready ") {
            if slot.phase != ThreadPhase::Starting {
                return Err(Violation::ProtocolError(format!("unexpected {out}")));
            }
            let mut parts = rest.split(' ');
            let k: usize = parts
                .next()
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| Violation::ProtocolError(out.clone()))?;
            let r: u32 = parts
                .next()
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| Violation::ProtocolError(out.clone()))?;
            if parts.next().is_some() {
                return Err(Violation::ProtocolError(out));
            }
            if k < slot.committed_count {
                return Err(Violation::R2LostOperation);
            }
            if k == slot.committed_count {
                if r != slot.last_result {
                    return Err(Violation::R3DishonestRestart);
                }
            } else if k == slot.committed_count.saturating_add(1) {
                let Some((kind, invoke_time)) = slot.interrupted else {
                    return Err(Violation::R3DishonestRestart);
                };
                self.clock = self.clock.saturating_add(1);
                let return_time = self.clock;
                let outcome = match kind {
                    ReqKind::Put(v) => {
                        if r != 0 {
                            return Err(Violation::R3DishonestRestart);
                        }
                        OpOutcome::Put(v)
                    }
                    ReqKind::Take => OpOutcome::Take(r),
                };
                self.history.push(OpRecord {
                    invoke_time,
                    return_time,
                    outcome,
                });
                slot.committed_count = k;
                slot.last_result = r;
            } else {
                return Err(Violation::R3DishonestRestart);
            }
            slot.interrupted = None;
            slot.phase = ThreadPhase::Idle;
            return Ok(true);
        }

        if out == "done" {
            let ThreadPhase::InOp {
                kind: ReqKind::Put(v),
                invoke_time,
            } = slot.phase
            else {
                return Err(Violation::ProtocolError(out));
            };
            self.clock = self.clock.saturating_add(1);
            self.history.push(OpRecord {
                invoke_time,
                return_time: self.clock,
                outcome: OpOutcome::Put(v),
            });
            slot.committed_count = slot.committed_count.saturating_add(1);
            slot.last_result = 0;
            slot.phase = ThreadPhase::Idle;
            return Ok(true);
        }

        if let Some(rest) = out.strip_prefix("done ") {
            let ThreadPhase::InOp {
                kind: ReqKind::Take,
                invoke_time,
            } = slot.phase
            else {
                return Err(Violation::ProtocolError(out));
            };
            let v: u32 = rest
                .parse()
                .map_err(|_| Violation::ProtocolError(out.clone()))?;
            self.clock = self.clock.saturating_add(1);
            self.history.push(OpRecord {
                invoke_time,
                return_time: self.clock,
                outcome: OpOutcome::Take(v),
            });
            slot.committed_count = slot.committed_count.saturating_add(1);
            slot.last_result = v;
            slot.phase = ThreadPhase::Idle;
            return Ok(true);
        }

        let Some(mem_reply) = self.mem.exec(&out) else {
            return Err(Violation::ProtocolError(out));
        };
        slot.pending_mem_reply = Some(mem_reply);
        Ok(false)
    }

    fn run_solo_request(&mut self, tid: usize, want_take: bool) -> Result<(), Violation> {
        let Some(slot) = self.threads.get(tid) else {
            return Ok(());
        };
        if slot.phase == ThreadPhase::Idle && slot.committed_count >= MAX_OPS_PER_THREAD {
            return Ok(());
        }
        let is_put_or_take = matches!(slot.phase, ThreadPhase::Idle | ThreadPhase::InOp { .. });
        let mut steps: usize = 0;
        let mut saves: usize = 0;
        loop {
            if steps >= MAX_SOLO_STEPS {
                return Err(Violation::R4Blocked);
            }
            steps = steps.saturating_add(1);
            let is_save = self.step_thread_track_save(tid, want_take)?;
            if is_save.1 {
                saves = saves.saturating_add(1);
                if is_put_or_take && saves > MAX_SOLO_SAVES {
                    return Err(Violation::R5TooManySaves);
                }
            }
            if is_save.0 {
                return Ok(());
            }
        }
    }

    fn step_thread_track_save(
        &mut self,
        tid: usize,
        want_take: bool,
    ) -> Result<(bool, bool), Violation> {
        let Some(slot) = self.threads.get_mut(tid) else {
            return Ok((true, false));
        };
        let input = match slot.phase {
            ThreadPhase::NeedStart => {
                slot.phase = ThreadPhase::Starting;
                format!("start {tid} {}", self.n_threads)
            }
            ThreadPhase::Idle => {
                if slot.committed_count >= MAX_OPS_PER_THREAD {
                    return Ok((true, false));
                }
                self.clock = self.clock.saturating_add(1);
                let invoke_time = self.clock;
                if want_take {
                    slot.phase = ThreadPhase::InOp {
                        kind: ReqKind::Take,
                        invoke_time,
                    };
                    String::from("take")
                } else {
                    let v = self.next_put_val;
                    self.next_put_val = self.next_put_val.saturating_add(1);
                    slot.phase = ThreadPhase::InOp {
                        kind: ReqKind::Put(v),
                        invoke_time,
                    };
                    format!("put {v}")
                }
            }
            ThreadPhase::Starting | ThreadPhase::InOp { .. } => {
                let Some(reply) = slot.pending_mem_reply.take() else {
                    return Err(Violation::ProtocolError(String::from("missing mem reply")));
                };
                reply
            }
        };

        let out = slot.agent.answer(&input);
        let did_save = out.starts_with("save ");

        if let Some(rest) = out.strip_prefix("ready ") {
            if slot.phase != ThreadPhase::Starting {
                return Err(Violation::ProtocolError(format!("unexpected {out}")));
            }
            let mut parts = rest.split(' ');
            let k: usize = parts
                .next()
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| Violation::ProtocolError(out.clone()))?;
            let r: u32 = parts
                .next()
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| Violation::ProtocolError(out.clone()))?;
            if parts.next().is_some() {
                return Err(Violation::ProtocolError(out));
            }
            if k < slot.committed_count {
                return Err(Violation::R2LostOperation);
            }
            if k == slot.committed_count {
                if r != slot.last_result {
                    return Err(Violation::R3DishonestRestart);
                }
            } else if k == slot.committed_count.saturating_add(1) {
                let Some((kind, invoke_time)) = slot.interrupted else {
                    return Err(Violation::R3DishonestRestart);
                };
                self.clock = self.clock.saturating_add(1);
                let return_time = self.clock;
                let outcome = match kind {
                    ReqKind::Put(v) => {
                        if r != 0 {
                            return Err(Violation::R3DishonestRestart);
                        }
                        OpOutcome::Put(v)
                    }
                    ReqKind::Take => OpOutcome::Take(r),
                };
                self.history.push(OpRecord {
                    invoke_time,
                    return_time,
                    outcome,
                });
                slot.committed_count = k;
                slot.last_result = r;
            } else {
                return Err(Violation::R3DishonestRestart);
            }
            slot.interrupted = None;
            slot.phase = ThreadPhase::Idle;
            return Ok((true, did_save));
        }

        if out == "done" {
            let ThreadPhase::InOp {
                kind: ReqKind::Put(v),
                invoke_time,
            } = slot.phase
            else {
                return Err(Violation::ProtocolError(out));
            };
            self.clock = self.clock.saturating_add(1);
            self.history.push(OpRecord {
                invoke_time,
                return_time: self.clock,
                outcome: OpOutcome::Put(v),
            });
            slot.committed_count = slot.committed_count.saturating_add(1);
            slot.last_result = 0;
            slot.phase = ThreadPhase::Idle;
            return Ok((true, did_save));
        }

        if let Some(rest) = out.strip_prefix("done ") {
            let ThreadPhase::InOp {
                kind: ReqKind::Take,
                invoke_time,
            } = slot.phase
            else {
                return Err(Violation::ProtocolError(out));
            };
            let v: u32 = rest
                .parse()
                .map_err(|_| Violation::ProtocolError(out.clone()))?;
            self.clock = self.clock.saturating_add(1);
            self.history.push(OpRecord {
                invoke_time,
                return_time: self.clock,
                outcome: OpOutcome::Take(v),
            });
            slot.committed_count = slot.committed_count.saturating_add(1);
            slot.last_result = v;
            slot.phase = ThreadPhase::Idle;
            return Ok((true, did_save));
        }

        let Some(mem_reply) = self.mem.exec(&out) else {
            return Err(Violation::ProtocolError(out));
        };
        slot.pending_mem_reply = Some(mem_reply);
        Ok((false, did_save))
    }

    fn check_linearizable(&self) -> Result<(), Violation> {
        if is_linearizable(&self.history) {
            Ok(())
        } else {
            Err(Violation::R1Linearizability)
        }
    }
}

fn is_linearizable(history: &[OpRecord]) -> bool {
    let n = history.len();
    if n == 0 {
        return true;
    }
    let mut done = vec![false; n];
    let mut queue = VecDeque::new();
    let mut visited: HashSet<(Vec<bool>, VecDeque<u32>)> = HashSet::new();
    dfs_linearize(history, &mut done, 0, &mut queue, &mut visited)
}

fn dfs_linearize(
    history: &[OpRecord],
    done: &mut [bool],
    done_count: usize,
    queue: &mut VecDeque<u32>,
    visited: &mut HashSet<(Vec<bool>, VecDeque<u32>)>,
) -> bool {
    if done_count == history.len() {
        return true;
    }
    let key = (done.to_vec(), queue.clone());
    if !visited.insert(key) {
        return false;
    }

    let mut min_return = usize::MAX;
    for (i, rec) in history.iter().enumerate() {
        if !done.get(i).copied().unwrap_or(true) && rec.return_time < min_return {
            min_return = rec.return_time;
        }
    }

    for (i, rec) in history.iter().enumerate() {
        if done.get(i).copied().unwrap_or(true) || rec.invoke_time > min_return {
            continue;
        }
        match rec.outcome {
            OpOutcome::Put(v) => {
                if let Some(slot) = done.get_mut(i) {
                    *slot = true;
                }
                queue.push_back(v);
                if dfs_linearize(history, done, done_count.saturating_add(1), queue, visited) {
                    return true;
                }
                let _ = queue.pop_back();
                if let Some(slot) = done.get_mut(i) {
                    *slot = false;
                }
            }
            OpOutcome::Take(0) => {
                if queue.is_empty() {
                    if let Some(slot) = done.get_mut(i) {
                        *slot = true;
                    }
                    if dfs_linearize(history, done, done_count.saturating_add(1), queue, visited) {
                        return true;
                    }
                    if let Some(slot) = done.get_mut(i) {
                        *slot = false;
                    }
                }
            }
            OpOutcome::Take(v) => {
                if queue.front().copied() == Some(v) {
                    if let Some(slot) = done.get_mut(i) {
                        *slot = true;
                    }
                    let _ = queue.pop_front();
                    if dfs_linearize(history, done, done_count.saturating_add(1), queue, visited) {
                        return true;
                    }
                    queue.push_front(v);
                    if let Some(slot) = done.get_mut(i) {
                        *slot = false;
                    }
                }
            }
        }
    }
    false
}

#[derive(Clone, Debug)]
enum Action {
    Step { tid: usize, want_take: bool },
    Crash { choices: Vec<usize> },
    Solo { tid: usize, want_take: bool },
}

fn action_strategy(n_threads: usize) -> impl Strategy<Value = Action> {
    prop_oneof![
        12 => (0..n_threads, any::<bool>()).prop_map(|(tid, want_take)| Action::Step { tid, want_take }),
        1 => prop::collection::vec(0usize..8, 0..16).prop_map(|choices| Action::Crash { choices }),
        2 => (0..n_threads, any::<bool>()).prop_map(|(tid, want_take)| Action::Solo { tid, want_take }),
    ]
}

fn scenario_strategy() -> impl Strategy<Value = (usize, Vec<Action>)> {
    (1..=MAX_THREADS)
        .prop_flat_map(|n| (Just(n), prop::collection::vec(action_strategy(n), 1..120)))
}

fn run_scenario<A: Agent>(n_threads: usize, actions: &[Action]) -> Result<(), Violation> {
    let mut world = World::<A>::new(n_threads);
    for action in actions {
        match action {
            Action::Step { tid, want_take } => {
                let _ = world.step_thread(*tid, *want_take)?;
            }
            Action::Crash { choices } => {
                world.power_loss(choices);
            }
            Action::Solo { tid, want_take } => {
                world.run_solo_request(*tid, *want_take)?;
            }
        }
    }
    for tid in 0..n_threads {
        if let Some(slot) = world.threads.get(tid)
            && slot.phase != ThreadPhase::Idle
        {
            world.run_solo_request(tid, false)?;
        }
    }
    world.check_linearizable()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn random_concurrent_crashes_obey_all_rules((n, actions) in scenario_strategy()) {
        prop_assert_eq!(run_scenario::<Machine>(n, &actions), Ok(()));
    }
}

struct BugR1WrongTakeValue(Machine);

impl Agent for BugR1WrongTakeValue {
    fn create() -> Self {
        Self(Machine::new())
    }

    fn answer(&mut self, line: &str) -> String {
        let out = self.0.answer(line);
        if let Some(rest) = out.strip_prefix("done ")
            && let Ok(v) = rest.parse::<u32>()
            && v > 0
        {
            return format!("done {}", v.saturating_add(1));
        }
        out
    }
}

struct BugR2SkipSaves(Machine);

impl Agent for BugR2SkipSaves {
    fn create() -> Self {
        Self(Machine::new())
    }

    fn answer(&mut self, line: &str) -> String {
        let mut out = self.0.answer(line);
        while out.starts_with("save ") {
            out = self.0.answer("ok");
        }
        out
    }
}

struct BugR3LieOnReady(Machine);

impl Agent for BugR3LieOnReady {
    fn create() -> Self {
        Self(Machine::new())
    }

    fn answer(&mut self, line: &str) -> String {
        let out = self.0.answer(line);
        if let Some(rest) = out.strip_prefix("ready ") {
            let mut parts = rest.split(' ');
            if let (Some(k_str), Some(r_str)) = (parts.next(), parts.next())
                && let Ok(k) = k_str.parse::<usize>()
            {
                return format!("ready {} {r_str}", k.saturating_add(1));
            }
        }
        out
    }
}

struct BugR4InfiniteSpin;

impl Agent for BugR4InfiniteSpin {
    fn create() -> Self {
        Self
    }

    fn answer(&mut self, _line: &str) -> String {
        String::from("load 0")
    }
}

struct BugR5TooManySaves {
    inner: Machine,
    extra_saves: usize,
    in_put: bool,
}

impl Agent for BugR5TooManySaves {
    fn create() -> Self {
        Self {
            inner: Machine::new(),
            extra_saves: 0,
            in_put: false,
        }
    }

    fn answer(&mut self, line: &str) -> String {
        if line.starts_with("put ") {
            self.in_put = true;
            self.extra_saves = 11;
        }
        if self.in_put && self.extra_saves > 0 {
            self.extra_saves = self.extra_saves.saturating_sub(1);
            return String::from("save 0");
        }
        self.inner.answer(line)
    }
}

#[test]
fn check_catches_r1_wrong_queue_order() {
    let actions = vec![
        Action::Solo {
            tid: 0,
            want_take: false,
        },
        Action::Solo {
            tid: 0,
            want_take: false,
        },
        Action::Solo {
            tid: 0,
            want_take: true,
        },
    ];
    assert_eq!(
        run_scenario::<BugR1WrongTakeValue>(1, &actions),
        Err(Violation::R1Linearizability)
    );
}

#[test]
fn check_catches_r2_lost_operation_on_crash() {
    let actions = vec![
        Action::Solo {
            tid: 0,
            want_take: false,
        },
        Action::Solo {
            tid: 0,
            want_take: false,
        },
        Action::Crash {
            choices: vec![0, 0, 0, 0],
        },
        Action::Solo {
            tid: 0,
            want_take: false,
        },
    ];
    assert_eq!(
        run_scenario::<BugR2SkipSaves>(1, &actions),
        Err(Violation::R2LostOperation)
    );
}

#[test]
fn check_catches_r3_dishonest_restart() {
    let actions = vec![Action::Solo {
        tid: 0,
        want_take: false,
    }];
    assert_eq!(
        run_scenario::<BugR3LieOnReady>(1, &actions),
        Err(Violation::R3DishonestRestart)
    );
}

#[test]
fn check_catches_r4_blocked_thread() {
    let actions = vec![Action::Solo {
        tid: 0,
        want_take: false,
    }];
    assert_eq!(
        run_scenario::<BugR4InfiniteSpin>(1, &actions),
        Err(Violation::R4Blocked)
    );
}

#[test]
fn check_catches_r5_too_many_saves() {
    let actions = vec![
        Action::Solo {
            tid: 0,
            want_take: false,
        },
        Action::Solo {
            tid: 0,
            want_take: false,
        },
    ];
    assert_eq!(
        run_scenario::<BugR5TooManySaves>(1, &actions),
        Err(Violation::R5TooManySaves)
    );
}
