use std::collections::{HashSet, VecDeque};

use proptest::prelude::*;
use solution::Machine;

const NUM_WORDS: usize = 8;
const MAX_THREADS: usize = 6;
const MAX_SOLO_STEPS: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum LockMode {
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ReqKind {
    LockRead,
    LockWrite,
    Unlock,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum MemOp {
    Load { word: usize },
    Store { word: usize, value: u32 },
    Cas { word: usize, old: u32, new: u32 },
    Add { word: usize, delta: u32 },
    Wait { word: usize, value: u32 },
    Wake { word: usize, count: u32 },
    Done,
    GaveUp,
}

fn parse_op(line: &str) -> Result<MemOp, String> {
    let parts: Vec<&str> = line.split(' ').collect();
    let parse_word = |s: &str| -> Result<usize, String> {
        let w: usize = s.parse().map_err(|_| format!("bad word: {line}"))?;
        if w >= NUM_WORDS {
            return Err(format!("word out of range: {line}"));
        }
        Ok(w)
    };
    let parse_u32 =
        |s: &str| -> Result<u32, String> { s.parse().map_err(|_| format!("bad u32: {line}")) };
    match parts.as_slice() {
        ["load", w] => Ok(MemOp::Load {
            word: parse_word(w)?,
        }),
        ["store", w, v] => Ok(MemOp::Store {
            word: parse_word(w)?,
            value: parse_u32(v)?,
        }),
        ["cas", w, o, n] => Ok(MemOp::Cas {
            word: parse_word(w)?,
            old: parse_u32(o)?,
            new: parse_u32(n)?,
        }),
        ["add", w, d] => Ok(MemOp::Add {
            word: parse_word(w)?,
            delta: parse_u32(d)?,
        }),
        ["wait", w, v] => Ok(MemOp::Wait {
            word: parse_word(w)?,
            value: parse_u32(v)?,
        }),
        ["wake", w, n] => Ok(MemOp::Wake {
            word: parse_word(w)?,
            count: parse_u32(n)?,
        }),
        ["done"] => Ok(MemOp::Done),
        ["gave_up"] => Ok(MemOp::GaveUp),
        _ => Err(format!("malformed op: {line}")),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum ThreadStatus {
    Idle,
    Holding(LockMode),
    Running {
        req: ReqKind,
        cancelled: bool,
        quiet_required: bool,
        pending: MemOp,
    },
    Sleeping {
        req: ReqKind,
        word: usize,
        quiet_required: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Thread {
    tid: usize,
    machine: Machine,
    status: ThreadStatus,
    was_holding: Option<LockMode>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RuleViolation {
    Protocol,
    R1,
    R2,
    R3,
    R4,
    R5,
    R6,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    None,
    SkipWriteCheck,
    DropWake,
    ReaderBargesPastWriter,
    UnnecessaryReadWait,
    SpinForever,
    WakeWhenQuiet,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct World {
    mem: [u32; NUM_WORDS],
    threads: Vec<Thread>,
    must_precede: Vec<(usize, usize)>,
}

impl World {
    fn new(thread_count: usize) -> Self {
        Self::new_with_mem(thread_count, [0; NUM_WORDS])
    }

    fn new_with_ids(tids: &[usize], mem: [u32; NUM_WORDS]) -> Self {
        assert!((1..=MAX_THREADS).contains(&tids.len()));
        let mut threads = Vec::with_capacity(tids.len());
        for &tid in tids {
            assert!((1..=MAX_THREADS).contains(&tid));
            let mut machine = Machine::new();
            let reply = machine.answer(&format!("thread {tid}"));
            assert_eq!(reply, "done");
            threads.push(Thread {
                tid,
                machine,
                status: ThreadStatus::Idle,
                was_holding: None,
            });
        }
        Self {
            mem,
            threads,
            must_precede: Vec::new(),
        }
    }

    fn new_with_mem(thread_count: usize, mem: [u32; NUM_WORDS]) -> Self {
        let tids: Vec<usize> = (1..=thread_count).collect();
        Self::new_with_ids(&tids, mem)
    }

    fn any_other_active_or_holding(&self, idx: usize) -> bool {
        self.threads
            .iter()
            .enumerate()
            .any(|(j, t)| j != idx && !matches!(t.status, ThreadStatus::Idle))
    }

    fn any_writer_holding_or_acquiring_or_unlocking_write(&self, idx: usize) -> bool {
        self.threads.iter().enumerate().any(|(j, t)| {
            if j == idx {
                return false;
            }
            match t.status {
                ThreadStatus::Holding(LockMode::Write)
                | ThreadStatus::Running {
                    req: ReqKind::LockWrite,
                    ..
                }
                | ThreadStatus::Sleeping {
                    req: ReqKind::LockWrite,
                    ..
                } => true,
                ThreadStatus::Running {
                    req: ReqKind::Unlock,
                    ..
                } => t.was_holding == Some(LockMode::Write),
                ThreadStatus::Idle
                | ThreadStatus::Holding(LockMode::Read)
                | ThreadStatus::Running {
                    req: ReqKind::LockRead,
                    ..
                }
                | ThreadStatus::Sleeping {
                    req: ReqKind::LockRead | ReqKind::Unlock,
                    ..
                } => false,
            }
        })
    }

    fn issue_request(
        &mut self,
        idx: usize,
        req: ReqKind,
        fault: Fault,
    ) -> Result<(), (RuleViolation, String)> {
        let tid = self.threads[idx].tid;
        let is_valid = matches!(
            (&self.threads[idx].status, req),
            (ThreadStatus::Idle, ReqKind::LockRead | ReqKind::LockWrite)
                | (ThreadStatus::Holding(_), ReqKind::Unlock)
        );
        if !is_valid {
            return Err((RuleViolation::Protocol, "invalid request state".to_owned()));
        }

        let quiet_required = !self.any_other_active_or_holding(idx);
        let r4_required = req == ReqKind::LockRead
            && !self.any_writer_holding_or_acquiring_or_unlocking_write(idx);

        for (j, t) in self.threads.iter_mut().enumerate() {
            if j != idx {
                match &mut t.status {
                    ThreadStatus::Running { quiet_required, .. }
                    | ThreadStatus::Sleeping { quiet_required, .. } => {
                        *quiet_required = false;
                    }
                    ThreadStatus::Idle | ThreadStatus::Holding(_) => {}
                }
            }
        }

        if let ReqKind::LockRead | ReqKind::LockWrite = req {
            let b_mode = match req {
                ReqKind::LockRead => LockMode::Read,
                ReqKind::LockWrite => LockMode::Write,
                ReqKind::Unlock => unreachable!(),
            };
            for (a_idx, other) in self.threads.iter().enumerate() {
                if a_idx == idx {
                    continue;
                }
                if let ThreadStatus::Sleeping { req: a_req, .. } = other.status {
                    let a_mode = match a_req {
                        ReqKind::LockRead => LockMode::Read,
                        ReqKind::LockWrite => LockMode::Write,
                        ReqKind::Unlock => continue,
                    };
                    if (a_mode == LockMode::Write || b_mode == LockMode::Write)
                        && !self.must_precede.contains(&(a_idx, idx))
                    {
                        self.must_precede.push((a_idx, idx));
                    }
                }
            }
        }

        let prev_holding = match self.threads[idx].status {
            ThreadStatus::Holding(m) => Some(m),
            ThreadStatus::Idle | ThreadStatus::Running { .. } | ThreadStatus::Sleeping { .. } => {
                None
            }
        };
        let req_str = match req {
            ReqKind::LockRead => "lock_read",
            ReqKind::LockWrite => "lock_write",
            ReqKind::Unlock => "unlock",
        };
        let raw_op = self.threads[idx].machine.answer(req_str);
        let op = maybe_inject_fault(fault, tid, req, &raw_op, &self.mem, None)
            .map_err(|e| (RuleViolation::Protocol, e))?;
        self.threads[idx].was_holding = prev_holding;
        self.threads[idx].status = ThreadStatus::Running {
            req,
            cancelled: false,
            quiet_required,
            pending: op,
        };

        if fault == Fault::SkipWriteCheck && req == ReqKind::LockWrite {
            self.threads[idx].status = ThreadStatus::Running {
                req,
                cancelled: false,
                quiet_required,
                pending: MemOp::Done,
            };
        }

        if r4_required {
            self.check_r4_solo(idx, fault)?;
        }

        self.check_r5_solo(idx, fault)?;
        Ok(())
    }

    fn step_thread(
        &mut self,
        idx: usize,
        fault: Fault,
        wake_pick_rev: bool,
    ) -> Result<(), (RuleViolation, String)> {
        let ThreadStatus::Running {
            req,
            cancelled,
            quiet_required,
            pending,
        } = self.threads[idx].status
        else {
            return Err((
                RuleViolation::Protocol,
                "stepped non-running thread".to_owned(),
            ));
        };

        if quiet_required && matches!(pending, MemOp::Wait { .. } | MemOp::Wake { .. }) {
            return Err((RuleViolation::R6, format!("quiet violated by {pending:?}")));
        }

        let tid = self.threads[idx].tid;

        match pending {
            MemOp::Load { word } => {
                let val = self.mem[word];
                let raw_op = if fault == Fault::SpinForever {
                    format!("load {word}")
                } else {
                    self.threads[idx].machine.answer(&val.to_string())
                };
                let op = maybe_inject_fault(fault, tid, req, &raw_op, &self.mem, Some(pending))
                    .map_err(|e| (RuleViolation::Protocol, e))?;
                self.threads[idx].status = ThreadStatus::Running {
                    req,
                    cancelled,
                    quiet_required,
                    pending: op,
                };
            }
            MemOp::Store { word, value } => {
                self.mem[word] = value;
                let raw_op = self.threads[idx].machine.answer("ok");
                let op = parse_op(&raw_op).map_err(|e| (RuleViolation::Protocol, e))?;
                self.threads[idx].status = ThreadStatus::Running {
                    req,
                    cancelled,
                    quiet_required,
                    pending: op,
                };
            }
            MemOp::Cas { word, old, new } => {
                let seen = self.mem[word];
                if seen == old {
                    self.mem[word] = new;
                }
                let raw_op = self.threads[idx].machine.answer(&seen.to_string());
                let op = maybe_inject_fault(fault, tid, req, &raw_op, &self.mem, Some(pending))
                    .map_err(|e| (RuleViolation::Protocol, e))?;
                self.threads[idx].status = ThreadStatus::Running {
                    req,
                    cancelled,
                    quiet_required,
                    pending: op,
                };
            }
            MemOp::Add { word, delta } => {
                let seen = self.mem[word];
                self.mem[word] = seen.wrapping_add(delta);
                let raw_op = self.threads[idx].machine.answer(&seen.to_string());
                let op = parse_op(&raw_op).map_err(|e| (RuleViolation::Protocol, e))?;
                self.threads[idx].status = ThreadStatus::Running {
                    req,
                    cancelled,
                    quiet_required,
                    pending: op,
                };
            }
            MemOp::Wait { word, value } => {
                if cancelled {
                    return Err((
                        RuleViolation::Protocol,
                        "thread called wait after cancel".to_owned(),
                    ));
                }
                if self.mem[word] == value {
                    self.threads[idx].status = ThreadStatus::Sleeping {
                        req,
                        word,
                        quiet_required,
                    };
                } else {
                    let raw_op = self.threads[idx].machine.answer("stale");
                    let op = parse_op(&raw_op).map_err(|e| (RuleViolation::Protocol, e))?;
                    self.threads[idx].status = ThreadStatus::Running {
                        req,
                        cancelled,
                        quiet_required,
                        pending: op,
                    };
                }
            }
            MemOp::Wake { word, count } => {
                let mut woke_count: u32 = 0;
                if fault != Fault::DropWake {
                    let mut sleepers: Vec<usize> = self
                        .threads
                        .iter()
                        .enumerate()
                        .filter_map(|(j, t)| match t.status {
                            ThreadStatus::Sleeping { word: sw, .. } if sw == word => Some(j),
                            ThreadStatus::Idle
                            | ThreadStatus::Holding(_)
                            | ThreadStatus::Running { .. }
                            | ThreadStatus::Sleeping { .. } => None,
                        })
                        .collect();
                    if wake_pick_rev {
                        sleepers.reverse();
                    }
                    let take_count = usize::try_from(count).unwrap_or(usize::MAX);
                    for j in sleepers.into_iter().take(take_count) {
                        self.wake_sleeping(j, "woke", false, fault)?;
                        woke_count = woke_count.saturating_add(1);
                    }
                }
                let raw_op = self.threads[idx].machine.answer(&woke_count.to_string());
                let op = parse_op(&raw_op).map_err(|e| (RuleViolation::Protocol, e))?;
                self.threads[idx].status = ThreadStatus::Running {
                    req,
                    cancelled,
                    quiet_required,
                    pending: op,
                };
            }
            MemOp::Done => {
                match req {
                    ReqKind::LockRead => {
                        self.check_r3_on_acquire(idx)?;
                        self.must_precede.retain(|&(a, b)| a != idx && b != idx);
                        self.threads[idx].status = ThreadStatus::Holding(LockMode::Read);
                    }
                    ReqKind::LockWrite => {
                        self.check_r3_on_acquire(idx)?;
                        self.must_precede.retain(|&(a, b)| a != idx && b != idx);
                        self.threads[idx].status = ThreadStatus::Holding(LockMode::Write);
                    }
                    ReqKind::Unlock => {
                        self.threads[idx].status = ThreadStatus::Idle;
                        self.threads[idx].was_holding = None;
                    }
                }
                self.check_r1()?;
            }
            MemOp::GaveUp => {
                if !cancelled || req == ReqKind::Unlock {
                    return Err((
                        RuleViolation::Protocol,
                        "gave_up without cancel or during unlock".to_owned(),
                    ));
                }
                self.must_precede.retain(|&(a, b)| a != idx && b != idx);
                self.threads[idx].status = ThreadStatus::Idle;
                self.threads[idx].was_holding = None;
            }
        }

        self.check_r1()?;
        self.check_r2()?;
        Ok(())
    }

    fn wake_sleeping(
        &mut self,
        idx: usize,
        kind: &str,
        is_cancel: bool,
        fault: Fault,
    ) -> Result<(), (RuleViolation, String)> {
        let ThreadStatus::Sleeping {
            req,
            quiet_required,
            ..
        } = self.threads[idx].status
        else {
            return Err((
                RuleViolation::Protocol,
                "woke non-sleeping thread".to_owned(),
            ));
        };
        if is_cancel {
            self.must_precede.retain(|&(a, _)| a != idx);
        }
        let raw_op = self.threads[idx].machine.answer(kind);
        let tid = self.threads[idx].tid;
        let op = maybe_inject_fault(fault, tid, req, &raw_op, &self.mem, None)
            .map_err(|e| (RuleViolation::Protocol, e))?;
        self.threads[idx].status = ThreadStatus::Running {
            req,
            cancelled: is_cancel,
            quiet_required,
            pending: op,
        };
        Ok(())
    }

    fn check_r1(&self) -> Result<(), (RuleViolation, String)> {
        let mut readers = 0;
        let mut writers = 0;
        for t in &self.threads {
            match t.status {
                ThreadStatus::Holding(LockMode::Read) => readers += 1,
                ThreadStatus::Holding(LockMode::Write) => writers += 1,
                ThreadStatus::Idle
                | ThreadStatus::Running { .. }
                | ThreadStatus::Sleeping { .. } => {}
            }
        }
        if writers > 1 || (writers == 1 && readers > 0) {
            Err((
                RuleViolation::R1,
                format!("exclusion violated: writers={writers}, readers={readers}"),
            ))
        } else {
            Ok(())
        }
    }

    fn check_r2(&self) -> Result<(), (RuleViolation, String)> {
        let mut any_sleeping = false;
        let mut sleeping_modes = Vec::new();
        let mut holding_modes = Vec::new();
        for t in &self.threads {
            match t.status {
                ThreadStatus::Running { .. } => return Ok(()),
                ThreadStatus::Sleeping { req, .. } => {
                    any_sleeping = true;
                    match req {
                        ReqKind::LockRead => sleeping_modes.push(LockMode::Read),
                        ReqKind::LockWrite => sleeping_modes.push(LockMode::Write),
                        ReqKind::Unlock => {
                            return Err((
                                RuleViolation::R2,
                                "thread sleeping in unlock".to_owned(),
                            ));
                        }
                    }
                }
                ThreadStatus::Holding(m) => holding_modes.push(m),
                ThreadStatus::Idle => {}
            }
        }
        if !any_sleeping {
            return Ok(());
        }
        let has_conflicting_wait = sleeping_modes.iter().any(|&s| {
            holding_modes
                .iter()
                .any(|&h| s == LockMode::Write || h == LockMode::Write)
        });
        if has_conflicting_wait {
            Ok(())
        } else {
            Err((
                RuleViolation::R2,
                format!(
                    "deadlock/lost wake: sleepers={sleeping_modes:?}, holders={holding_modes:?}"
                ),
            ))
        }
    }

    fn check_r3_on_acquire(&self, idx: usize) -> Result<(), (RuleViolation, String)> {
        if let Some(&(a, _)) = self.must_precede.iter().find(|&&(_, b)| b == idx) {
            Err((
                RuleViolation::R3,
                format!(
                    "thread {} acquired before sleeping thread {}",
                    idx + 1,
                    a + 1
                ),
            ))
        } else {
            Ok(())
        }
    }

    fn check_r4_solo(&self, idx: usize, fault: Fault) -> Result<(), (RuleViolation, String)> {
        let mut clone = self.clone();
        for _ in 0..MAX_SOLO_STEPS {
            match clone.threads[idx].status {
                ThreadStatus::Holding(LockMode::Read) => return Ok(()),
                ThreadStatus::Running {
                    pending: MemOp::Wait { .. },
                    ..
                } => {
                    return Err((
                        RuleViolation::R4,
                        "lock_read called wait when no writer held or waited".to_owned(),
                    ));
                }
                ThreadStatus::Running { .. } => {
                    clone.step_thread(idx, fault, false)?;
                }
                ThreadStatus::Sleeping { .. } => {
                    return Err((
                        RuleViolation::R4,
                        "lock_read slept when no writer held or waited".to_owned(),
                    ));
                }
                ThreadStatus::Idle | ThreadStatus::Holding(LockMode::Write) => {
                    return Err((
                        RuleViolation::Protocol,
                        "unexpected state during R4 probe".to_owned(),
                    ));
                }
            }
        }
        Err((
            RuleViolation::R4,
            "lock_read did not finish within 60 solo steps".to_owned(),
        ))
    }

    fn check_r5_solo(&self, idx: usize, fault: Fault) -> Result<(), (RuleViolation, String)> {
        let mut clone = self.clone();
        for _ in 0..MAX_SOLO_STEPS {
            match clone.threads[idx].status {
                ThreadStatus::Idle | ThreadStatus::Holding(_) | ThreadStatus::Sleeping { .. } => {
                    return Ok(());
                }
                ThreadStatus::Running { .. } => {
                    let res = clone.step_thread(idx, fault, false);
                    if let Err((RuleViolation::R2, _)) = res {
                        return Ok(());
                    }
                    res?;
                }
            }
        }
        Err((
            RuleViolation::R5,
            "thread did not finish or sleep within 60 solo steps".to_owned(),
        ))
    }
}

fn maybe_inject_fault(
    fault: Fault,
    tid: usize,
    req: ReqKind,
    raw_op: &str,
    mem: &[u32; NUM_WORDS],
    prev_op: Option<MemOp>,
) -> Result<MemOp, String> {
    let op = parse_op(raw_op)?;
    match fault {
        Fault::None | Fault::DropWake | Fault::SpinForever => Ok(op),
        Fault::SkipWriteCheck => {
            if req == ReqKind::LockWrite {
                Ok(MemOp::Done)
            } else {
                Ok(op)
            }
        }
        Fault::ReaderBargesPastWriter => {
            if req == ReqKind::LockRead
                && matches!(prev_op, Some(MemOp::Load { word: 0 }))
                && (mem[0] & (1 << 30)) == 0
                && (mem[0] & 0x00FF_FFFF) != 0
            {
                Ok(MemOp::Done)
            } else {
                Ok(op)
            }
        }
        Fault::UnnecessaryReadWait => {
            if req == ReqKind::LockRead && matches!(op, MemOp::Cas { word: 0, .. }) {
                Ok(MemOp::Wait {
                    word: tid,
                    value: mem[tid],
                })
            } else {
                Ok(op)
            }
        }
        Fault::WakeWhenQuiet => {
            if req == ReqKind::Unlock && matches!(op, MemOp::Done) {
                Ok(MemOp::Wake { word: 1, count: 1 })
            } else {
                Ok(op)
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Action {
    ReqRead(usize),
    ReqWrite(usize),
    ReqUnlock(usize),
    Step(usize),
    SpuriousWake(usize),
    Cancel(usize),
}

fn run_actions(
    thread_count: usize,
    actions: &[Action],
    fault: Fault,
) -> Result<World, (RuleViolation, String)> {
    let mut world = World::new(thread_count);
    for &action in actions {
        match action {
            Action::ReqRead(i) => {
                let idx = i % thread_count;
                if matches!(world.threads[idx].status, ThreadStatus::Idle) {
                    world.issue_request(idx, ReqKind::LockRead, fault)?;
                }
            }
            Action::ReqWrite(i) => {
                let idx = i % thread_count;
                if matches!(world.threads[idx].status, ThreadStatus::Idle) {
                    world.issue_request(idx, ReqKind::LockWrite, fault)?;
                }
            }
            Action::ReqUnlock(i) => {
                let idx = i % thread_count;
                if matches!(world.threads[idx].status, ThreadStatus::Holding(_)) {
                    world.issue_request(idx, ReqKind::Unlock, fault)?;
                }
            }
            Action::Step(i) => {
                let idx = i % thread_count;
                if matches!(world.threads[idx].status, ThreadStatus::Running { .. }) {
                    world.step_thread(idx, fault, i % 2 == 1)?;
                }
            }
            Action::SpuriousWake(i) => {
                let idx = i % thread_count;
                if matches!(world.threads[idx].status, ThreadStatus::Sleeping { .. }) {
                    world.wake_sleeping(idx, "woke", false, fault)?;
                    world.check_r5_solo(idx, fault)?;
                }
            }
            Action::Cancel(i) => {
                let idx = i % thread_count;
                if matches!(world.threads[idx].status, ThreadStatus::Sleeping { .. }) {
                    world.wake_sleeping(idx, "cancel", true, fault)?;
                    world.check_r5_solo(idx, fault)?;
                }
            }
        }
    }
    Ok(world)
}

fn action_strategy(thread_count: usize) -> impl Strategy<Value = Vec<Action>> {
    let action = (0..thread_count, 0u8..12).prop_map(|(idx, kind)| match kind {
        0..=1 => Action::ReqRead(idx),
        2..=3 => Action::ReqWrite(idx),
        4 => Action::ReqUnlock(idx),
        5..=8 => Action::Step(idx),
        9 => Action::SpuriousWake(idx),
        _ => Action::Cancel(idx),
    });
    prop::collection::vec(action, 0..160)
}

fn high_contention_strategy() -> impl Strategy<Value = Vec<Action>> {
    let action = (0..6usize, 0u8..14).prop_map(|(idx, kind)| match kind {
        0 => Action::ReqRead(idx),
        1 => Action::ReqWrite(idx),
        2 => Action::ReqUnlock(idx),
        3..=9 => Action::Step(idx),
        10 => Action::SpuriousWake(idx),
        _ => Action::Cancel(idx),
    });
    prop::collection::vec(action, 0..240)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn random_schedules_up_to_six_threads(
        thread_count in 1usize..=6,
        actions in action_strategy(6),
    ) {
        let res = run_actions(thread_count, &actions, Fault::None);
        prop_assert!(res.is_ok(), "failed: {:?}", res);
    }

    #[test]
    fn random_high_contention_six_threads(actions in high_contention_strategy()) {
        let res = run_actions(6, &actions, Fault::None);
        prop_assert!(res.is_ok(), "failed: {:?}", res);
    }
}

#[test]
fn planted_bug_r1_is_caught() {
    let actions = [
        Action::ReqRead(0),
        Action::Step(0),
        Action::Step(0),
        Action::Step(0),
        Action::ReqWrite(1),
        Action::Step(1),
    ];
    let err = run_actions(2, &actions, Fault::SkipWriteCheck).unwrap_err();
    assert_eq!(err.0, RuleViolation::R1);
}

#[test]
fn planted_bug_r2_is_caught() {
    let actions = [
        Action::ReqWrite(0),
        Action::Step(0),
        Action::Step(0),
        Action::Step(0),
        Action::ReqWrite(1),
        Action::Step(1),
        Action::Step(1),
        Action::Step(1),
        Action::Step(1),
        Action::ReqUnlock(0),
        Action::Step(0),
        Action::Step(0),
        Action::Step(0),
        Action::Step(0),
        Action::Step(0),
    ];
    let err = run_actions(2, &actions, Fault::DropWake).unwrap_err();
    assert_eq!(err.0, RuleViolation::R2);
}

#[test]
fn planted_bug_r3_is_caught() {
    let actions = [
        Action::ReqRead(0),
        Action::Step(0),
        Action::Step(0),
        Action::Step(0),
        Action::ReqWrite(1),
        Action::Step(1),
        Action::Step(1),
        Action::Step(1),
        Action::Step(1),
        Action::ReqRead(2),
        Action::Step(2),
        Action::Step(2),
    ];
    let err = run_actions(3, &actions, Fault::ReaderBargesPastWriter).unwrap_err();
    assert_eq!(err.0, RuleViolation::R3);
}

#[test]
fn planted_bug_r4_is_caught() {
    let actions = [Action::ReqRead(0)];
    let err = run_actions(2, &actions, Fault::UnnecessaryReadWait).unwrap_err();
    assert_eq!(err.0, RuleViolation::R4);
}

#[test]
fn planted_bug_r5_is_caught() {
    let actions = [Action::ReqWrite(0)];
    let err = run_actions(2, &actions, Fault::SpinForever).unwrap_err();
    assert_eq!(err.0, RuleViolation::R5);
}

#[test]
fn planted_bug_r6_is_caught() {
    let actions = [
        Action::ReqWrite(0),
        Action::Step(0),
        Action::Step(0),
        Action::Step(0),
        Action::ReqUnlock(0),
        Action::Step(0),
        Action::Step(0),
        Action::Step(0),
    ];
    let err = run_actions(2, &actions, Fault::WakeWhenQuiet).unwrap_err();
    assert_eq!(err.0, RuleViolation::R6);
}

#[test]
fn cancel_writer_wakes_queued_readers_behind_it() {
    let mut world = World::new(3);
    world
        .issue_request(0, ReqKind::LockRead, Fault::None)
        .unwrap();
    while matches!(world.threads[0].status, ThreadStatus::Running { .. }) {
        world.step_thread(0, Fault::None, false).unwrap();
    }
    assert_eq!(
        world.threads[0].status,
        ThreadStatus::Holding(LockMode::Read)
    );

    world
        .issue_request(1, ReqKind::LockWrite, Fault::None)
        .unwrap();
    while matches!(world.threads[1].status, ThreadStatus::Running { .. }) {
        world.step_thread(1, Fault::None, false).unwrap();
    }
    assert!(matches!(
        world.threads[1].status,
        ThreadStatus::Sleeping { .. }
    ));

    world
        .issue_request(2, ReqKind::LockRead, Fault::None)
        .unwrap();
    while matches!(world.threads[2].status, ThreadStatus::Running { .. }) {
        world.step_thread(2, Fault::None, false).unwrap();
    }
    assert!(matches!(
        world.threads[2].status,
        ThreadStatus::Sleeping { .. }
    ));

    world.wake_sleeping(1, "cancel", true, Fault::None).unwrap();
    while matches!(world.threads[1].status, ThreadStatus::Running { .. }) {
        world.step_thread(1, Fault::None, false).unwrap();
    }
    assert_eq!(world.threads[1].status, ThreadStatus::Idle);

    while matches!(world.threads[2].status, ThreadStatus::Running { .. }) {
        world.step_thread(2, Fault::None, false).unwrap();
    }
    assert_eq!(
        world.threads[2].status,
        ThreadStatus::Holding(LockMode::Read)
    );
}

#[test]
fn cancel_after_grant_returns_done_and_holds_lock() {
    let mut world = World::new(2);
    world
        .issue_request(0, ReqKind::LockWrite, Fault::None)
        .unwrap();
    while matches!(world.threads[0].status, ThreadStatus::Running { .. }) {
        world.step_thread(0, Fault::None, false).unwrap();
    }
    world
        .issue_request(1, ReqKind::LockWrite, Fault::None)
        .unwrap();
    while matches!(world.threads[1].status, ThreadStatus::Running { .. }) {
        world.step_thread(1, Fault::None, false).unwrap();
    }
    assert!(matches!(
        world.threads[1].status,
        ThreadStatus::Sleeping { .. }
    ));

    world
        .issue_request(0, ReqKind::Unlock, Fault::None)
        .unwrap();
    world.step_thread(0, Fault::None, false).unwrap();
    world.step_thread(0, Fault::None, false).unwrap();

    world.wake_sleeping(1, "cancel", true, Fault::None).unwrap();
    while matches!(world.threads[1].status, ThreadStatus::Running { .. }) {
        world.step_thread(1, Fault::None, false).unwrap();
    }
    assert_eq!(
        world.threads[1].status,
        ThreadStatus::Holding(LockMode::Write)
    );

    while matches!(world.threads[0].status, ThreadStatus::Running { .. }) {
        world.step_thread(0, Fault::None, false).unwrap();
    }
    assert_eq!(world.threads[0].status, ThreadStatus::Idle);
}

#[test]
fn seq_wrap_around_u32_max() {
    let mem = [
        0,
        u32::MAX,
        u32::MAX,
        u32::MAX,
        u32::MAX,
        u32::MAX,
        u32::MAX,
        0,
    ];
    let mut world = World::new_with_mem(2, mem);
    for _ in 0..4 {
        world
            .issue_request(0, ReqKind::LockWrite, Fault::None)
            .unwrap();
        while matches!(world.threads[0].status, ThreadStatus::Running { .. }) {
            world.step_thread(0, Fault::None, false).unwrap();
        }
        world
            .issue_request(1, ReqKind::LockWrite, Fault::None)
            .unwrap();
        while matches!(world.threads[1].status, ThreadStatus::Running { .. }) {
            world.step_thread(1, Fault::None, false).unwrap();
        }
        world
            .issue_request(0, ReqKind::Unlock, Fault::None)
            .unwrap();
        while matches!(world.threads[0].status, ThreadStatus::Running { .. }) {
            world.step_thread(0, Fault::None, false).unwrap();
        }
        while matches!(world.threads[1].status, ThreadStatus::Running { .. }) {
            world.step_thread(1, Fault::None, false).unwrap();
        }
        assert_eq!(
            world.threads[1].status,
            ThreadStatus::Holding(LockMode::Write)
        );
        world
            .issue_request(1, ReqKind::Unlock, Fault::None)
            .unwrap();
        while matches!(world.threads[1].status, ThreadStatus::Running { .. }) {
            world.step_thread(1, Fault::None, false).unwrap();
        }
    }
}

#[test]
fn delayed_stale_notify_does_not_break_next_request() {
    let mut world = World::new(2);
    world
        .issue_request(0, ReqKind::LockWrite, Fault::None)
        .unwrap();
    while matches!(world.threads[0].status, ThreadStatus::Running { .. }) {
        world.step_thread(0, Fault::None, false).unwrap();
    }
    world
        .issue_request(1, ReqKind::LockWrite, Fault::None)
        .unwrap();
    while matches!(world.threads[1].status, ThreadStatus::Running { .. }) {
        world.step_thread(1, Fault::None, false).unwrap();
    }

    world
        .issue_request(0, ReqKind::Unlock, Fault::None)
        .unwrap();
    world.step_thread(0, Fault::None, false).unwrap();
    world.step_thread(0, Fault::None, false).unwrap();

    world.wake_sleeping(1, "woke", false, Fault::None).unwrap();
    while matches!(world.threads[1].status, ThreadStatus::Running { .. }) {
        world.step_thread(1, Fault::None, false).unwrap();
    }
    world
        .issue_request(1, ReqKind::Unlock, Fault::None)
        .unwrap();
    while matches!(world.threads[1].status, ThreadStatus::Running { .. }) {
        world.step_thread(1, Fault::None, false).unwrap();
    }

    world
        .issue_request(1, ReqKind::LockWrite, Fault::None)
        .unwrap();
    while matches!(world.threads[1].status, ThreadStatus::Running { .. }) {
        world.step_thread(1, Fault::None, false).unwrap();
    }
    while matches!(world.threads[0].status, ThreadStatus::Running { .. }) {
        world.step_thread(0, Fault::None, false).unwrap();
    }
    assert_eq!(world.threads[0].status, ThreadStatus::Idle);
    assert_eq!(
        world.threads[1].status,
        ThreadStatus::Holding(LockMode::Write)
    );
}

#[test]
fn non_contiguous_thread_ids_work() {
    let mut world = World::new_with_ids(&[2, 5, 6], [0; NUM_WORDS]);
    world
        .issue_request(2, ReqKind::LockWrite, Fault::None)
        .unwrap();
    while matches!(world.threads[2].status, ThreadStatus::Running { .. }) {
        world.step_thread(2, Fault::None, false).unwrap();
    }
    world
        .issue_request(0, ReqKind::LockRead, Fault::None)
        .unwrap();
    while matches!(world.threads[0].status, ThreadStatus::Running { .. }) {
        world.step_thread(0, Fault::None, false).unwrap();
    }
    world
        .issue_request(1, ReqKind::LockRead, Fault::None)
        .unwrap();
    while matches!(world.threads[1].status, ThreadStatus::Running { .. }) {
        world.step_thread(1, Fault::None, false).unwrap();
    }
    world
        .issue_request(2, ReqKind::Unlock, Fault::None)
        .unwrap();
    while matches!(world.threads[2].status, ThreadStatus::Running { .. }) {
        world.step_thread(2, Fault::None, false).unwrap();
    }
    while matches!(world.threads[0].status, ThreadStatus::Running { .. }) {
        world.step_thread(0, Fault::None, false).unwrap();
    }
    while matches!(world.threads[1].status, ThreadStatus::Running { .. }) {
        world.step_thread(1, Fault::None, false).unwrap();
    }
    assert_eq!(
        world.threads[0].status,
        ThreadStatus::Holding(LockMode::Read)
    );
    assert_eq!(
        world.threads[1].status,
        ThreadStatus::Holding(LockMode::Read)
    );
}

#[test]
fn six_threads_full_queue_and_max_notify_steps() {
    let mut world = World::new(6);
    world
        .issue_request(0, ReqKind::LockWrite, Fault::None)
        .unwrap();
    while matches!(world.threads[0].status, ThreadStatus::Running { .. }) {
        world.step_thread(0, Fault::None, false).unwrap();
    }
    for i in 1..6 {
        world
            .issue_request(i, ReqKind::LockRead, Fault::None)
            .unwrap();
        while matches!(world.threads[i].status, ThreadStatus::Running { .. }) {
            world.step_thread(i, Fault::None, false).unwrap();
        }
        assert!(matches!(
            world.threads[i].status,
            ThreadStatus::Sleeping { .. }
        ));
    }
    let mut steps = 0usize;
    world
        .issue_request(0, ReqKind::Unlock, Fault::None)
        .unwrap();
    steps += 1;
    while matches!(world.threads[0].status, ThreadStatus::Running { .. }) {
        world.step_thread(0, Fault::None, false).unwrap();
        steps += 1;
    }
    assert!(steps <= MAX_SOLO_STEPS);
    for i in 1..6 {
        while matches!(world.threads[i].status, ThreadStatus::Running { .. }) {
            world.step_thread(i, Fault::None, false).unwrap();
        }
        assert_eq!(
            world.threads[i].status,
            ThreadStatus::Holding(LockMode::Read)
        );
    }
}

#[test]
fn exhaustive_two_threads_bfs() {
    let start = World::new(2);
    let mut seen: HashSet<World> = HashSet::new();
    let mut queue: VecDeque<World> = VecDeque::new();
    seen.insert(start.clone());
    queue.push_back(start);

    let max_states = 80_000usize;
    let mut explored = 0usize;
    while let Some(world) = queue.pop_front() {
        explored += 1;
        if explored > max_states {
            break;
        }
        world.check_r1().unwrap();
        world.check_r2().unwrap();

        let mut nexts: Vec<World> = Vec::new();
        for idx in 0..2 {
            match world.threads[idx].status {
                ThreadStatus::Idle => {
                    for req in [ReqKind::LockRead, ReqKind::LockWrite] {
                        let mut nw = world.clone();
                        nw.issue_request(idx, req, Fault::None).unwrap();
                        nexts.push(nw);
                    }
                }
                ThreadStatus::Holding(_) => {
                    let mut nw = world.clone();
                    nw.issue_request(idx, ReqKind::Unlock, Fault::None).unwrap();
                    nexts.push(nw);
                }
                ThreadStatus::Running { .. } => {
                    let mut nw = world.clone();
                    nw.step_thread(idx, Fault::None, false).unwrap();
                    nexts.push(nw);
                }
                ThreadStatus::Sleeping { .. } => {
                    let mut nw1 = world.clone();
                    nw1.wake_sleeping(idx, "woke", false, Fault::None).unwrap();
                    nw1.check_r5_solo(idx, Fault::None).unwrap();
                    nexts.push(nw1);

                    let mut nw2 = world.clone();
                    nw2.wake_sleeping(idx, "cancel", true, Fault::None).unwrap();
                    nw2.check_r5_solo(idx, Fault::None).unwrap();
                    nexts.push(nw2);
                }
            }
        }
        for nw in nexts {
            if seen.insert(nw.clone()) {
                queue.push_back(nw);
            }
        }
    }
    assert!(explored > 100);
}
