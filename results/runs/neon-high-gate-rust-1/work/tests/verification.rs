use std::collections::{HashSet, VecDeque};
use std::hash::Hash;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use proptest::prelude::*;
use solution::Machine;

const MAX_SOLO_STEPS: usize = 60;

trait ThreadMachine: Clone + Eq + Hash {
    fn create() -> Self;
    fn answer(&mut self, line: &str) -> String;
}

impl ThreadMachine for Machine {
    fn create() -> Self {
        Self::new()
    }

    fn answer(&mut self, line: &str) -> String {
        Self::answer(self, line)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Mode {
    Read,
    Write,
}

impl Mode {
    fn conflicts(self, other: Self) -> bool {
        match (self, other) {
            (Self::Read, Self::Read) => false,
            (Self::Read, Self::Write) | (Self::Write, Self::Read | Self::Write) => true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum RequestKind {
    LockRead,
    LockWrite,
    Unlock(Mode),
}

impl RequestKind {
    fn lock_mode(self) -> Option<Mode> {
        match self {
            Self::LockRead => Some(Mode::Read),
            Self::LockWrite => Some(Mode::Write),
            Self::Unlock(_) => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ParsedOp {
    Load(usize),
    Store(usize, u32),
    Cas(usize, u32, u32),
    Add(usize, u32),
    Wait(usize, u32),
    Wake(usize, u32),
    Done,
    GaveUp,
}

fn parse_word(token: &str) -> Result<usize, Violation> {
    let word = token
        .parse::<usize>()
        .map_err(|_| Violation::Protocol(format!("bad word: {token}")))?;
    if word < 8 {
        Ok(word)
    } else {
        Err(Violation::Protocol(format!("word out of range: {word}")))
    }
}

fn parse_u32(token: &str) -> Result<u32, Violation> {
    token
        .parse::<u32>()
        .map_err(|_| Violation::Protocol(format!("bad u32: {token}")))
}

fn parse_op(line: &str) -> Result<ParsedOp, Violation> {
    let parts: Vec<&str> = line.split(' ').collect();
    match parts.as_slice() {
        ["load", w] => Ok(ParsedOp::Load(parse_word(w)?)),
        ["store", w, v] => Ok(ParsedOp::Store(parse_word(w)?, parse_u32(v)?)),
        ["cas", w, old, new] => Ok(ParsedOp::Cas(
            parse_word(w)?,
            parse_u32(old)?,
            parse_u32(new)?,
        )),
        ["add", w, d] => Ok(ParsedOp::Add(parse_word(w)?, parse_u32(d)?)),
        ["wait", w, v] => Ok(ParsedOp::Wait(parse_word(w)?, parse_u32(v)?)),
        ["wake", w, n] => Ok(ParsedOp::Wake(parse_word(w)?, parse_u32(n)?)),
        ["done"] => Ok(ParsedOp::Done),
        ["gave_up"] => Ok(ParsedOp::GaveUp),
        _ => Err(Violation::Protocol(format!("invalid output: {line:?}"))),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Pending {
    Op(ParsedOp),
    Sleeping { word: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ThreadStatus {
    Idle,
    Holding(Mode),
    InRequest {
        request: RequestKind,
        pending: Pending,
        cancelled: bool,
        solo_so_far: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ThreadSlot<M> {
    machine: M,
    status: ThreadStatus,
    must_precede: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Violation {
    Protocol(String),
    R1Exclusion,
    R2UselessSleep,
    R3FifoOrder,
    R4ReaderBlocked,
    R5BusyWait,
    R6NoisyWhenFree,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    StartLockRead(usize),
    StartLockWrite(usize),
    StartUnlock(usize),
    StepOp(usize),
    WakeChoice { thread: usize, mask: u8 },
    SpuriousWake(usize),
    Cancel(usize),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct World<M> {
    memory: [u32; 8],
    threads: Vec<ThreadSlot<M>>,
}

fn bit_of(idx: usize) -> u8 {
    1u8 << u8::try_from(idx).unwrap()
}

impl<M: ThreadMachine> World<M> {
    fn new(num_threads: usize) -> Result<Self, Violation> {
        assert!((1..=6).contains(&num_threads));
        let mut memory = [0u32; 8];
        let mut threads = Vec::with_capacity(num_threads);
        for idx in 0..num_threads {
            let mut machine = M::create();
            let mut line = machine.answer(&format!("thread {}", idx + 1));
            let mut steps = 0usize;
            loop {
                steps += 1;
                if steps > MAX_SOLO_STEPS {
                    return Err(Violation::R5BusyWait);
                }
                match parse_op(&line)? {
                    ParsedOp::Done => break,
                    ParsedOp::Load(w) => {
                        line = machine.answer(&memory[w].to_string());
                    }
                    ParsedOp::Store(w, v) => {
                        memory[w] = v;
                        line = machine.answer("ok");
                    }
                    ParsedOp::Cas(w, old, new) => {
                        let seen = memory[w];
                        if seen == old {
                            memory[w] = new;
                        }
                        line = machine.answer(&seen.to_string());
                    }
                    ParsedOp::Add(w, d) => {
                        let seen = memory[w];
                        memory[w] = seen.wrapping_add(d);
                        line = machine.answer(&seen.to_string());
                    }
                    ParsedOp::Wait(_, _) | ParsedOp::Wake(_, _) | ParsedOp::GaveUp => {
                        return Err(Violation::Protocol("invalid op during thread init".into()));
                    }
                }
            }
            threads.push(ThreadSlot {
                machine,
                status: ThreadStatus::Idle,
                must_precede: 0,
            });
        }
        Ok(Self { memory, threads })
    }

    fn other_threads_all_idle(&self, except: usize) -> bool {
        self.threads
            .iter()
            .enumerate()
            .all(|(i, slot)| i == except || matches!(slot.status, ThreadStatus::Idle))
    }

    fn mark_all_contended(&mut self, except: usize) {
        for (i, slot) in self.threads.iter_mut().enumerate() {
            if i != except
                && let ThreadStatus::InRequest { solo_so_far, .. } = &mut slot.status
            {
                *solo_so_far = false;
            }
        }
    }

    fn clear_precedence_for(&mut self, resolved_thread: usize) {
        let mask = !bit_of(resolved_thread);
        for slot in &mut self.threads {
            slot.must_precede &= mask;
        }
    }

    fn sleeping_on(&self, word: usize) -> Vec<usize> {
        self.threads
            .iter()
            .enumerate()
            .filter_map(|(i, slot)| match slot.status {
                ThreadStatus::InRequest {
                    pending: Pending::Sleeping { word: w },
                    ..
                } if w == word => Some(i),
                ThreadStatus::Idle | ThreadStatus::Holding(_) | ThreadStatus::InRequest { .. } => {
                    None
                }
            })
            .collect()
    }

    fn no_writer_active(&self) -> bool {
        self.threads.iter().all(|slot| match slot.status {
            ThreadStatus::Idle | ThreadStatus::Holding(Mode::Read) => true,
            ThreadStatus::Holding(Mode::Write) => false,
            ThreadStatus::InRequest { request, .. } => match request {
                RequestKind::LockRead | RequestKind::Unlock(Mode::Read) => true,
                RequestKind::LockWrite | RequestKind::Unlock(Mode::Write) => false,
            },
        })
    }

    fn all_idle(&self) -> bool {
        self.threads
            .iter()
            .all(|slot| matches!(slot.status, ThreadStatus::Idle))
    }

    fn check_next_op(
        request: RequestKind,
        cancelled: bool,
        solo_so_far: bool,
        op: ParsedOp,
    ) -> Result<(), Violation> {
        if cancelled && matches!(op, ParsedOp::Wait(_, _)) {
            return Err(Violation::Protocol("wait issued after cancel".into()));
        }
        if matches!(op, ParsedOp::GaveUp) {
            if !cancelled {
                return Err(Violation::Protocol("gave_up without cancel".into()));
            }
            if matches!(request, RequestKind::Unlock(_)) {
                return Err(Violation::Protocol("gave_up during unlock".into()));
            }
        }
        if solo_so_far && matches!(op, ParsedOp::Wait(_, _) | ParsedOp::Wake(_, _)) {
            return Err(Violation::R6NoisyWhenFree);
        }
        Ok(())
    }

    fn apply(&mut self, action: Action) -> Result<(), Violation> {
        match action {
            Action::StartLockRead(t) => self.start_lock(t, Mode::Read)?,
            Action::StartLockWrite(t) => self.start_lock(t, Mode::Write)?,
            Action::StartUnlock(t) => self.start_unlock(t)?,
            Action::StepOp(t) => self.step_op(t, None)?,
            Action::WakeChoice { thread, mask } => self.step_op(thread, Some(mask))?,
            Action::SpuriousWake(t) => self.spurious_wake(t)?,
            Action::Cancel(t) => self.cancel_sleeper(t)?,
        }
        self.check_invariants()
    }

    fn start_lock(&mut self, t: usize, mode: Mode) -> Result<(), Violation> {
        assert!(matches!(self.threads[t].status, ThreadStatus::Idle));
        let solo = self.other_threads_all_idle(t);
        self.mark_all_contended(t);

        let mut precede = 0u8;
        for (a, slot) in self.threads.iter().enumerate() {
            if a == t {
                continue;
            }
            if let ThreadStatus::InRequest {
                request,
                pending: Pending::Sleeping { .. },
                ..
            } = slot.status
                && let Some(other_mode) = request.lock_mode()
                && other_mode.conflicts(mode)
            {
                precede |= bit_of(a);
            }
        }
        self.threads[t].must_precede = precede;

        let (request, cmd) = match mode {
            Mode::Read => (RequestKind::LockRead, "lock_read"),
            Mode::Write => (RequestKind::LockWrite, "lock_write"),
        };
        let reply = self.threads[t].machine.answer(cmd);
        let op = parse_op(&reply)?;
        Self::check_next_op(request, false, solo, op)?;
        self.threads[t].status = ThreadStatus::InRequest {
            request,
            pending: Pending::Op(op),
            cancelled: false,
            solo_so_far: solo,
        };
        Ok(())
    }

    fn start_unlock(&mut self, t: usize) -> Result<(), Violation> {
        let mode = match self.threads[t].status {
            ThreadStatus::Holding(mode) => mode,
            ThreadStatus::Idle | ThreadStatus::InRequest { .. } => {
                panic!("unlock called when thread is not holding lock")
            }
        };
        let solo = self.other_threads_all_idle(t);
        self.mark_all_contended(t);
        let request = RequestKind::Unlock(mode);
        let reply = self.threads[t].machine.answer("unlock");
        let op = parse_op(&reply)?;
        Self::check_next_op(request, false, solo, op)?;
        self.threads[t].status = ThreadStatus::InRequest {
            request,
            pending: Pending::Op(op),
            cancelled: false,
            solo_so_far: solo,
        };
        Ok(())
    }

    fn step_op(&mut self, t: usize, wake_mask: Option<u8>) -> Result<(), Violation> {
        let (request, op, cancelled, solo_so_far) = match self.threads[t].status {
            ThreadStatus::InRequest {
                request,
                pending: Pending::Op(op),
                cancelled,
                solo_so_far,
            } => (request, op, cancelled, solo_so_far),
            ThreadStatus::Idle
            | ThreadStatus::Holding(_)
            | ThreadStatus::InRequest {
                pending: Pending::Sleeping { .. },
                ..
            } => panic!("step_op called on thread without runnable op"),
        };

        match op {
            ParsedOp::Load(w) => {
                let val = self.memory[w];
                self.deliver_reply(t, request, cancelled, solo_so_far, &val.to_string())?;
            }
            ParsedOp::Store(w, v) => {
                self.memory[w] = v;
                self.deliver_reply(t, request, cancelled, solo_so_far, "ok")?;
            }
            ParsedOp::Cas(w, old, new) => {
                let seen = self.memory[w];
                if seen == old {
                    self.memory[w] = new;
                }
                self.deliver_reply(t, request, cancelled, solo_so_far, &seen.to_string())?;
            }
            ParsedOp::Add(w, d) => {
                let seen = self.memory[w];
                self.memory[w] = seen.wrapping_add(d);
                self.deliver_reply(t, request, cancelled, solo_so_far, &seen.to_string())?;
            }
            ParsedOp::Wait(w, v) => {
                if cancelled {
                    return Err(Violation::Protocol("wait executed after cancel".into()));
                }
                if solo_so_far {
                    return Err(Violation::R6NoisyWhenFree);
                }
                if self.memory[w] == v {
                    self.threads[t].status = ThreadStatus::InRequest {
                        request,
                        pending: Pending::Sleeping { word: w },
                        cancelled,
                        solo_so_far,
                    };
                    if matches!(request, RequestKind::LockRead) && self.no_writer_active() {
                        return Err(Violation::R4ReaderBlocked);
                    }
                } else {
                    self.deliver_reply(t, request, cancelled, solo_so_far, "stale")?;
                }
            }
            ParsedOp::Wake(w, n) => {
                if solo_so_far {
                    return Err(Violation::R6NoisyWhenFree);
                }
                let sleepers = self.sleeping_on(w);
                let limit = usize::try_from(n).unwrap_or(usize::MAX).min(sleepers.len());
                let chosen: Vec<usize> = match wake_mask {
                    Some(mask) => sleepers
                        .iter()
                        .copied()
                        .filter(|&s| (mask & bit_of(s)) != 0)
                        .take(limit)
                        .collect(),
                    None => sleepers.into_iter().take(limit).collect(),
                };
                let woken_count = chosen.len();
                for sleeper in chosen {
                    self.wake_thread_with(sleeper, "woke", false)?;
                }
                self.deliver_reply(t, request, cancelled, solo_so_far, &woken_count.to_string())?;
            }
            ParsedOp::Done => match request {
                RequestKind::LockRead => {
                    if self.threads[t].must_precede != 0 {
                        return Err(Violation::R3FifoOrder);
                    }
                    self.clear_precedence_for(t);
                    self.threads[t].status = ThreadStatus::Holding(Mode::Read);
                }
                RequestKind::LockWrite => {
                    if self.threads[t].must_precede != 0 {
                        return Err(Violation::R3FifoOrder);
                    }
                    self.clear_precedence_for(t);
                    self.threads[t].status = ThreadStatus::Holding(Mode::Write);
                }
                RequestKind::Unlock(_) => {
                    self.threads[t].status = ThreadStatus::Idle;
                }
            },
            ParsedOp::GaveUp => {
                if !cancelled || matches!(request, RequestKind::Unlock(_)) {
                    return Err(Violation::Protocol("illegal gave_up".into()));
                }
                self.threads[t].must_precede = 0;
                self.threads[t].status = ThreadStatus::Idle;
            }
        }
        Ok(())
    }

    fn deliver_reply(
        &mut self,
        t: usize,
        request: RequestKind,
        cancelled: bool,
        solo_so_far: bool,
        reply: &str,
    ) -> Result<(), Violation> {
        let out = self.threads[t].machine.answer(reply);
        let next_op = parse_op(&out)?;
        Self::check_next_op(request, cancelled, solo_so_far, next_op)?;
        self.threads[t].status = ThreadStatus::InRequest {
            request,
            pending: Pending::Op(next_op),
            cancelled,
            solo_so_far,
        };
        Ok(())
    }

    fn wake_thread_with(
        &mut self,
        t: usize,
        signal: &str,
        is_cancel: bool,
    ) -> Result<(), Violation> {
        let (request, cancelled, solo_so_far) = match self.threads[t].status {
            ThreadStatus::InRequest {
                request,
                pending: Pending::Sleeping { .. },
                cancelled,
                solo_so_far,
            } => (request, cancelled || is_cancel, solo_so_far),
            ThreadStatus::Idle
            | ThreadStatus::Holding(_)
            | ThreadStatus::InRequest {
                pending: Pending::Op(_),
                ..
            } => panic!("wake called on non-sleeping thread"),
        };
        if is_cancel {
            self.clear_precedence_for(t);
        }
        self.deliver_reply(t, request, cancelled, solo_so_far, signal)
    }

    fn spurious_wake(&mut self, t: usize) -> Result<(), Violation> {
        self.wake_thread_with(t, "woke", false)
    }

    fn cancel_sleeper(&mut self, t: usize) -> Result<(), Violation> {
        self.wake_thread_with(t, "cancel", true)
    }

    fn check_invariants(&self) -> Result<(), Violation> {
        let mut write_holders = 0usize;
        let mut read_holders = 0usize;
        let mut any_runnable = false;
        let mut sleepers: Vec<Mode> = Vec::new();

        for slot in &self.threads {
            match slot.status {
                ThreadStatus::Idle => {}
                ThreadStatus::Holding(Mode::Write) => write_holders += 1,
                ThreadStatus::Holding(Mode::Read) => read_holders += 1,
                ThreadStatus::InRequest {
                    request,
                    pending: Pending::Sleeping { .. },
                    ..
                } => {
                    if let Some(mode) = request.lock_mode() {
                        sleepers.push(mode);
                    } else {
                        return Err(Violation::R2UselessSleep);
                    }
                }
                ThreadStatus::InRequest {
                    pending: Pending::Op(_),
                    ..
                } => {
                    any_runnable = true;
                }
            }
        }

        if write_holders > 1 || (write_holders == 1 && read_holders > 0) {
            return Err(Violation::R1Exclusion);
        }

        if !any_runnable && !sleepers.is_empty() {
            let justified = sleepers.iter().any(|&s_mode| {
                (write_holders > 0 && s_mode.conflicts(Mode::Write))
                    || (read_holders > 0 && s_mode.conflicts(Mode::Read))
            });
            if !justified {
                return Err(Violation::R2UselessSleep);
            }
        }

        Ok(())
    }

    fn check_r5_solo_progress(&self) -> Result<usize, Violation> {
        let mut max_steps = 0usize;
        for t in 0..self.threads.len() {
            if !matches!(
                self.threads[t].status,
                ThreadStatus::InRequest {
                    pending: Pending::Op(_),
                    ..
                }
            ) {
                continue;
            }
            let mut probe = self.clone();
            let mut steps = 0usize;
            while matches!(
                probe.threads[t].status,
                ThreadStatus::InRequest {
                    pending: Pending::Op(_),
                    ..
                }
            ) {
                steps += 1;
                if steps > MAX_SOLO_STEPS {
                    return Err(Violation::R5BusyWait);
                }
                probe.apply(Action::StepOp(t))?;
            }
            max_steps = max_steps.max(steps);
        }
        Ok(max_steps)
    }

    fn check_r4_readers_share(&self) -> Result<(), Violation> {
        if !self.no_writer_active() {
            return Ok(());
        }
        for t in 0..self.threads.len() {
            match self.threads[t].status {
                ThreadStatus::InRequest {
                    request: RequestKind::LockRead,
                    pending: Pending::Sleeping { .. },
                    ..
                } => return Err(Violation::R4ReaderBlocked),
                ThreadStatus::InRequest {
                    request: RequestKind::LockRead,
                    pending: Pending::Op(_),
                    ..
                } => {
                    let mut probe = self.clone();
                    Self::drive_solo_reader_to_hold(&mut probe, t)?;
                }
                ThreadStatus::Idle | ThreadStatus::Holding(_) | ThreadStatus::InRequest { .. } => {}
            }
        }
        if let Some(idle_t) = self
            .threads
            .iter()
            .position(|slot| matches!(slot.status, ThreadStatus::Idle))
        {
            let mut probe = self.clone();
            probe.apply(Action::StartLockRead(idle_t))?;
            Self::drive_solo_reader_to_hold(&mut probe, idle_t)?;
        }
        Ok(())
    }

    fn drive_solo_reader_to_hold(probe: &mut Self, t: usize) -> Result<(), Violation> {
        let was_cancelled = matches!(
            probe.threads[t].status,
            ThreadStatus::InRequest {
                cancelled: true,
                ..
            }
        );
        for _ in 0..MAX_SOLO_STEPS {
            match probe.threads[t].status {
                ThreadStatus::Holding(Mode::Read) => return Ok(()),
                ThreadStatus::Idle if was_cancelled => return Ok(()),
                ThreadStatus::InRequest {
                    pending: Pending::Sleeping { .. },
                    ..
                } => return Err(Violation::R4ReaderBlocked),
                ThreadStatus::InRequest {
                    pending: Pending::Op(_),
                    ..
                } => probe.apply(Action::StepOp(t))?,
                ThreadStatus::Idle | ThreadStatus::Holding(Mode::Write) => {
                    return Err(Violation::R4ReaderBlocked);
                }
            }
        }
        Err(Violation::R5BusyWait)
    }

    fn check_r6_quiet_when_free(&self) -> Result<(), Violation> {
        if !self.all_idle() {
            return Ok(());
        }
        for mode in [Mode::Read, Mode::Write] {
            let mut probe = self.clone();
            let start = match mode {
                Mode::Read => Action::StartLockRead(0),
                Mode::Write => Action::StartLockWrite(0),
            };
            probe.apply(start)?;
            Self::finish_solo_request(&mut probe, 0)?;
            probe.apply(Action::StartUnlock(0))?;
            Self::finish_solo_request(&mut probe, 0)?;
        }
        Ok(())
    }

    fn finish_solo_request(probe: &mut Self, t: usize) -> Result<(), Violation> {
        for _ in 0..MAX_SOLO_STEPS {
            match probe.threads[t].status {
                ThreadStatus::Idle | ThreadStatus::Holding(_) => return Ok(()),
                ThreadStatus::InRequest {
                    pending: Pending::Sleeping { .. },
                    ..
                } => return Err(Violation::R6NoisyWhenFree),
                ThreadStatus::InRequest {
                    pending: Pending::Op(_),
                    ..
                } => probe.apply(Action::StepOp(t))?,
            }
        }
        Err(Violation::R5BusyWait)
    }

    fn enabled_actions(&self) -> Vec<Action> {
        let mut actions = Vec::new();
        for (t, slot) in self.threads.iter().enumerate() {
            match slot.status {
                ThreadStatus::Idle => {
                    actions.push(Action::StartLockRead(t));
                    actions.push(Action::StartLockWrite(t));
                }
                ThreadStatus::Holding(_) => {
                    actions.push(Action::StartUnlock(t));
                }
                ThreadStatus::InRequest {
                    pending: Pending::Sleeping { .. },
                    ..
                } => {
                    actions.push(Action::SpuriousWake(t));
                    actions.push(Action::Cancel(t));
                }
                ThreadStatus::InRequest {
                    pending: Pending::Op(ParsedOp::Wake(w, n)),
                    ..
                } => {
                    let sleepers = self.sleeping_on(w);
                    let limit = usize::try_from(n).unwrap_or(usize::MAX).min(sleepers.len());
                    if limit == 0 || limit == sleepers.len() {
                        actions.push(Action::StepOp(t));
                    } else {
                        for mask in choose_masks(&sleepers, limit) {
                            actions.push(Action::WakeChoice { thread: t, mask });
                        }
                    }
                }
                ThreadStatus::InRequest {
                    pending: Pending::Op(_),
                    ..
                } => {
                    actions.push(Action::StepOp(t));
                }
            }
        }
        actions
    }
}

fn choose_masks(items: &[usize], count: usize) -> Vec<u8> {
    fn rec(items: &[usize], idx: usize, remaining: usize, current: u8, out: &mut Vec<u8>) {
        if remaining == 0 {
            out.push(current);
            return;
        }
        if idx + remaining > items.len() {
            return;
        }
        rec(
            items,
            idx + 1,
            remaining - 1,
            current | bit_of(items[idx]),
            out,
        );
        rec(items, idx + 1, remaining, current, out);
    }
    let mut out = Vec::new();
    rec(items, 0, count, 0, &mut out);
    out
}

fn explore_all_states<M: ThreadMachine>(num_threads: usize) -> Result<(usize, usize), Violation> {
    let start = World::<M>::new(num_threads)?;
    let mut visited: HashSet<World<M>> = HashSet::new();
    let mut queue: VecDeque<World<M>> = VecDeque::new();
    visited.insert(start.clone());
    queue.push_back(start);
    let mut max_solo_steps = 0usize;

    while let Some(state) = queue.pop_front() {
        state.check_invariants()?;
        max_solo_steps = max_solo_steps.max(state.check_r5_solo_progress()?);
        state.check_r4_readers_share()?;
        state.check_r6_quiet_when_free()?;

        for action in state.enabled_actions() {
            let mut next = state.clone();
            next.apply(action)?;
            if visited.insert(next.clone()) {
                queue.push_back(next);
            }
        }
    }

    Ok((visited.len(), max_solo_steps))
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct BugR1BrokenExclusion {
    id_assigned: bool,
}

impl ThreadMachine for BugR1BrokenExclusion {
    fn create() -> Self {
        Self { id_assigned: false }
    }

    fn answer(&mut self, line: &str) -> String {
        if !self.id_assigned && line.starts_with("thread ") {
            self.id_assigned = true;
            return "done".to_owned();
        }
        "done".to_owned()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct BugR2DropWake {
    inner: Machine,
    swallow_wake: bool,
}

impl ThreadMachine for BugR2DropWake {
    fn create() -> Self {
        Self {
            inner: Machine::new(),
            swallow_wake: false,
        }
    }

    fn answer(&mut self, line: &str) -> String {
        let out = self.inner.answer(line);
        if out.starts_with("wake ") {
            self.swallow_wake = true;
            return self.inner.answer("0");
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct BugR3ReaderBarge {
    inner: Machine,
    barge_expected: Option<u32>,
    barge_loading: bool,
    thread_bit: u32,
}

impl ThreadMachine for BugR3ReaderBarge {
    fn create() -> Self {
        Self {
            inner: Machine::new(),
            barge_expected: None,
            barge_loading: false,
            thread_bit: 0,
        }
    }

    fn answer(&mut self, line: &str) -> String {
        if let Some(rest) = line.strip_prefix("thread ") {
            let id = rest.parse::<u32>().unwrap();
            self.thread_bit = 1u32 << (id - 1);
            return self.inner.answer(line);
        }
        if line == "lock_read" {
            self.barge_loading = true;
            let _ = self.inner.answer(line);
            return "load 0".to_owned();
        }
        if self.barge_loading {
            self.barge_loading = false;
            let val = line.parse::<u32>().unwrap();
            self.barge_expected = Some(val);
            let next = val | self.thread_bit;
            return format!("cas 0 {val} {next}");
        }
        if let Some(expected) = self.barge_expected.take() {
            let seen = line.parse::<u32>().unwrap();
            if seen == expected {
                return "done".to_owned();
            }
            self.barge_expected = Some(seen);
            let next = seen | self.thread_bit;
            return format!("cas 0 {seen} {next}");
        }
        self.inner.answer(line)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct BugR4ExclusiveRead {
    inner: Machine,
}

impl ThreadMachine for BugR4ExclusiveRead {
    fn create() -> Self {
        Self {
            inner: Machine::new(),
        }
    }

    fn answer(&mut self, line: &str) -> String {
        if line == "lock_read" {
            self.inner.answer("lock_write")
        } else {
            self.inner.answer(line)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct BugR5SpinOnContention {
    inner: Machine,
    spinning: bool,
}

impl ThreadMachine for BugR5SpinOnContention {
    fn create() -> Self {
        Self {
            inner: Machine::new(),
            spinning: false,
        }
    }

    fn answer(&mut self, line: &str) -> String {
        if self.spinning {
            return "load 0".to_owned();
        }
        let out = self.inner.answer(line);
        if out.starts_with("wait ") {
            self.spinning = true;
            return "load 0".to_owned();
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct BugR6AlwaysWakeOnUnlock {
    inner: Machine,
    in_unlock: bool,
    waking: bool,
}

impl ThreadMachine for BugR6AlwaysWakeOnUnlock {
    fn create() -> Self {
        Self {
            inner: Machine::new(),
            in_unlock: false,
            waking: false,
        }
    }

    fn answer(&mut self, line: &str) -> String {
        if self.waking {
            self.waking = false;
            self.in_unlock = false;
            return "done".to_owned();
        }
        if line == "unlock" {
            self.in_unlock = true;
        }
        let out = self.inner.answer(line);
        if self.in_unlock && out == "done" {
            self.waking = true;
            return "wake 0 6".to_owned();
        }
        out
    }
}

#[test]
fn check_catches_r1_broken_exclusion() {
    let mut world = World::<BugR1BrokenExclusion>::new(2).unwrap();
    world.apply(Action::StartLockWrite(0)).unwrap();
    world.apply(Action::StepOp(0)).unwrap();
    world.apply(Action::StartLockRead(1)).unwrap();
    let result = world.apply(Action::StepOp(1));
    assert_eq!(result, Err(Violation::R1Exclusion));
}

#[test]
fn check_catches_r2_lost_wakeup() {
    let mut world = World::<BugR2DropWake>::new(2).unwrap();
    world.apply(Action::StartLockWrite(0)).unwrap();
    world.apply(Action::StepOp(0)).unwrap();
    world.apply(Action::StepOp(0)).unwrap();
    world.apply(Action::StartLockWrite(1)).unwrap();
    world.apply(Action::StepOp(1)).unwrap();
    world.apply(Action::StepOp(1)).unwrap();
    world.apply(Action::StepOp(1)).unwrap();
    world.apply(Action::StartUnlock(0)).unwrap();
    world.apply(Action::StepOp(0)).unwrap();
    world.apply(Action::StepOp(0)).unwrap();
    let result = world.apply(Action::StepOp(0));
    assert_eq!(result, Err(Violation::R2UselessSleep));
}

#[test]
fn check_catches_r3_reader_barging_past_sleeping_writer() {
    let mut world = World::<BugR3ReaderBarge>::new(3).unwrap();
    world.apply(Action::StartLockRead(0)).unwrap();
    world.apply(Action::StepOp(0)).unwrap();
    world.apply(Action::StepOp(0)).unwrap();

    world.apply(Action::StartLockWrite(1)).unwrap();
    world.apply(Action::StepOp(1)).unwrap();
    world.apply(Action::StepOp(1)).unwrap();
    world.apply(Action::StepOp(1)).unwrap();

    world.apply(Action::StartLockRead(2)).unwrap();
    world.apply(Action::StepOp(2)).unwrap();
    world.apply(Action::StepOp(2)).unwrap();
    let result = world.apply(Action::StepOp(2));
    assert_eq!(result, Err(Violation::R3FifoOrder));
}

#[test]
fn check_catches_r4_reader_blocked_by_reader() {
    let mut world = World::<BugR4ExclusiveRead>::new(2).unwrap();
    world.apply(Action::StartLockRead(0)).unwrap();
    world.apply(Action::StepOp(0)).unwrap();
    world.apply(Action::StepOp(0)).unwrap();
    let result = world.check_r4_readers_share();
    assert_eq!(result, Err(Violation::R4ReaderBlocked));
}

#[test]
fn check_catches_r5_busy_waiting() {
    let mut world = World::<BugR5SpinOnContention>::new(2).unwrap();
    world.apply(Action::StartLockWrite(0)).unwrap();
    world.apply(Action::StepOp(0)).unwrap();
    world.apply(Action::StepOp(0)).unwrap();
    world.apply(Action::StartLockWrite(1)).unwrap();
    let result = world.check_r5_solo_progress();
    assert_eq!(result, Err(Violation::R5BusyWait));
}

#[test]
fn check_catches_r6_noisy_unlock_when_free() {
    let world = World::<BugR6AlwaysWakeOnUnlock>::new(2).unwrap();
    let result = world.check_r6_quiet_when_free();
    assert_eq!(result, Err(Violation::R6NoisyWhenFree));
}

#[test]
fn exhaustive_model_check_one_thread() {
    let (states, max_steps) = explore_all_states::<Machine>(1).unwrap();
    assert!(states > 5);
    assert!(max_steps <= 2);
}

#[test]
fn exhaustive_model_check_two_threads() {
    let (states, max_steps) = explore_all_states::<Machine>(2).unwrap();
    assert!(states > 100);
    assert!(max_steps <= 4);
}

#[test]
fn exhaustive_model_check_three_threads() {
    let (states, max_steps) = explore_all_states::<Machine>(3).unwrap();
    assert!(states > 10_000);
    assert!(max_steps <= 4);
}

struct ProcessMachine {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl ProcessMachine {
    fn spawn() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_solution"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin,
            stdout,
        }
    }

    fn ask(&mut self, line: &str) -> String {
        writeln!(self.stdin, "{line}").unwrap();
        self.stdin.flush().unwrap();
        let mut response = String::new();
        let read = self.stdout.read_line(&mut response).unwrap();
        assert!(read > 0);
        response.trim_end_matches(['\r', '\n']).to_owned()
    }

    fn finish(self) {
        drop(self.stdin);
        let output = self.child.wait_with_output().unwrap();
        assert!(output.status.success());
        assert_eq!(output.stderr.len(), 0);
    }
}

#[test]
fn binary_end_to_end_protocol_and_clean_exit() {
    let mut writer = ProcessMachine::spawn();
    let mut reader = ProcessMachine::spawn();

    assert_eq!(writer.ask("thread 1"), "done");
    assert_eq!(reader.ask("thread 2"), "done");

    let mut mem = [0u32; 8];

    let ParsedOp::Cas(w, old, new) = parse_op(&writer.ask("lock_write")).unwrap() else {
        panic!("expected cas on write lock");
    };
    let seen = mem[w];
    if seen == old {
        mem[w] = new;
    }
    assert_eq!(writer.ask(&seen.to_string()), "done");

    let ParsedOp::Cas(w, old, new) = parse_op(&reader.ask("lock_read")).unwrap() else {
        panic!("expected fast-path cas on read lock");
    };
    let seen = mem[w];
    if seen == old {
        mem[w] = new;
    }
    let ParsedOp::Cas(w, old, new) = parse_op(&reader.ask(&seen.to_string())).unwrap() else {
        panic!("expected enqueue cas on read lock");
    };
    let seen = mem[w];
    if seen == old {
        mem[w] = new;
    }
    let ParsedOp::Wait(w, v) = parse_op(&reader.ask(&seen.to_string())).unwrap() else {
        panic!("expected wait after enqueue");
    };
    assert_eq!(mem[w], v);

    let ParsedOp::Load(w) = parse_op(&reader.ask("cancel")).unwrap() else {
        panic!("expected load after cancel");
    };
    let ParsedOp::Cas(w, old, new) = parse_op(&reader.ask(&mem[w].to_string())).unwrap() else {
        panic!("expected cas after cancel load");
    };
    let seen = mem[w];
    if seen == old {
        mem[w] = new;
    }
    assert_eq!(reader.ask(&seen.to_string()), "gave_up");

    let ParsedOp::Cas(w, old, new) = parse_op(&writer.ask("unlock")).unwrap() else {
        panic!("expected cas on unlock");
    };
    let seen = mem[w];
    if seen == old {
        mem[w] = new;
    }
    assert_eq!(writer.ask(&seen.to_string()), "done");
    assert_eq!(mem[0], 0);

    writer.finish();
    reader.finish();
}

#[test]
fn six_threads_full_queue_cancel_and_handoff_scenarios() {
    let mut world = World::<Machine>::new(6).unwrap();

    world.apply(Action::StartLockRead(0)).unwrap();
    while !matches!(world.threads[0].status, ThreadStatus::Holding(Mode::Read)) {
        world.apply(Action::StepOp(0)).unwrap();
    }

    world.apply(Action::StartLockWrite(1)).unwrap();
    while !matches!(
        world.threads[1].status,
        ThreadStatus::InRequest {
            pending: Pending::Sleeping { .. },
            ..
        }
    ) {
        world.apply(Action::StepOp(1)).unwrap();
    }

    for t in [2usize, 3, 4] {
        world.apply(Action::StartLockRead(t)).unwrap();
        while !matches!(
            world.threads[t].status,
            ThreadStatus::InRequest {
                pending: Pending::Sleeping { .. },
                ..
            }
        ) {
            world.apply(Action::StepOp(t)).unwrap();
        }
    }

    world.apply(Action::StartLockWrite(5)).unwrap();
    while !matches!(
        world.threads[5].status,
        ThreadStatus::InRequest {
            pending: Pending::Sleeping { .. },
            ..
        }
    ) {
        world.apply(Action::StepOp(5)).unwrap();
    }

    world.apply(Action::Cancel(1)).unwrap();
    while !matches!(world.threads[1].status, ThreadStatus::Idle) {
        world.apply(Action::StepOp(1)).unwrap();
    }

    for t in [2usize, 3, 4] {
        while !matches!(world.threads[t].status, ThreadStatus::Holding(Mode::Read)) {
            world.apply(Action::StepOp(t)).unwrap();
        }
    }

    while !matches!(
        world.threads[5].status,
        ThreadStatus::InRequest {
            pending: Pending::Sleeping { .. },
            ..
        }
    ) {
        world.apply(Action::StepOp(5)).unwrap();
    }

    for t in [0usize, 2, 3, 4] {
        world.apply(Action::StartUnlock(t)).unwrap();
        while !matches!(world.threads[t].status, ThreadStatus::Idle) {
            world.apply(Action::StepOp(t)).unwrap();
        }
    }

    while !matches!(world.threads[5].status, ThreadStatus::Holding(Mode::Write)) {
        world.apply(Action::StepOp(5)).unwrap();
    }

    world.apply(Action::StartUnlock(5)).unwrap();
    while !matches!(world.threads[5].status, ThreadStatus::Idle) {
        world.apply(Action::StepOp(5)).unwrap();
    }

    assert_eq!(world.memory[0], 0);
    world.check_r6_quiet_when_free().unwrap();
}

#[test]
fn cancel_after_handoff_before_wake_releases_cleanly() {
    let mut world = World::<Machine>::new(3).unwrap();

    world.apply(Action::StartLockWrite(0)).unwrap();
    while !matches!(world.threads[0].status, ThreadStatus::Holding(Mode::Write)) {
        world.apply(Action::StepOp(0)).unwrap();
    }

    for t in [1usize, 2] {
        world.apply(Action::StartLockWrite(t)).unwrap();
        while !matches!(
            world.threads[t].status,
            ThreadStatus::InRequest {
                pending: Pending::Sleeping { .. },
                ..
            }
        ) {
            world.apply(Action::StepOp(t)).unwrap();
        }
    }

    world.apply(Action::StartUnlock(0)).unwrap();
    world.apply(Action::StepOp(0)).unwrap();
    world.apply(Action::StepOp(0)).unwrap();

    world.apply(Action::Cancel(1)).unwrap();
    while !matches!(world.threads[1].status, ThreadStatus::Idle) {
        world.apply(Action::StepOp(1)).unwrap();
    }

    while !matches!(world.threads[0].status, ThreadStatus::Idle) {
        world.apply(Action::StepOp(0)).unwrap();
    }

    while !matches!(world.threads[2].status, ThreadStatus::Holding(Mode::Write)) {
        world.apply(Action::StepOp(2)).unwrap();
    }

    world.apply(Action::StartUnlock(2)).unwrap();
    while !matches!(world.threads[2].status, ThreadStatus::Idle) {
        world.apply(Action::StepOp(2)).unwrap();
    }

    assert_eq!(world.memory[0], 0);
    world.check_r6_quiet_when_free().unwrap();
}

fn run_random_schedule(
    num_threads: usize,
    choices: &[usize],
    favor_deep_queues: bool,
) -> Result<(), Violation> {
    let mut world = World::<Machine>::new(num_threads)?;
    for (step_idx, &choice) in choices.iter().enumerate() {
        let enabled = world.enabled_actions();
        let action = if favor_deep_queues && (choice % 5 != 0) {
            let non_wake_cancel: Vec<Action> = enabled
                .iter()
                .copied()
                .filter(|a| !matches!(a, Action::SpuriousWake(_) | Action::Cancel(_)))
                .collect();
            if non_wake_cancel.is_empty() {
                enabled[choice % enabled.len()]
            } else {
                non_wake_cancel[(choice / 5) % non_wake_cancel.len()]
            }
        } else {
            enabled[choice % enabled.len()]
        };
        world.apply(action)?;
        if step_idx % 2 == 0 {
            world.check_r5_solo_progress()?;
            world.check_r4_readers_share()?;
            world.check_r6_quiet_when_free()?;
        }
    }
    world.check_r5_solo_progress()?;
    world.check_r4_readers_share()?;
    world.check_r6_quiet_when_free()?;
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn random_schedules_up_to_six_threads_satisfy_all_rules(
        num_threads in 1usize..=6,
        choices in prop::collection::vec(any::<usize>(), 1..160),
    ) {
        prop_assert_eq!(run_random_schedule(num_threads, &choices, false), Ok(()));
    }

    #[test]
    fn random_schedules_six_threads_heavy_contention(
        choices in prop::collection::vec(any::<usize>(), 40..250),
    ) {
        prop_assert_eq!(run_random_schedule(6, &choices, false), Ok(()));
    }

    #[test]
    fn random_schedules_six_threads_deep_queues_and_cancels(
        choices in prop::collection::vec(any::<usize>(), 50..250),
    ) {
        prop_assert_eq!(run_random_schedule(6, &choices, true), Ok(()));
    }
}
