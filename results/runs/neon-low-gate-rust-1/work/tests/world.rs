use proptest::prelude::*;
use solution::{LockMode, Machine};

const NUM_THREADS: usize = 6;
const NUM_WORDS: usize = 8;
const MAX_SOLO_STEPS: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReqKind {
    LockRead,
    LockWrite,
    Unlock,
}

impl ReqKind {
    fn lock_mode(self) -> Option<LockMode> {
        match self {
            Self::LockRead => Some(LockMode::Read),
            Self::LockWrite => Some(LockMode::Write),
            Self::Unlock => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::LockRead => "lock_read",
            Self::LockWrite => "lock_write",
            Self::Unlock => "unlock",
        }
    }
}

fn conflicts(a: LockMode, b: LockMode) -> bool {
    matches!(a, LockMode::Write) || matches!(b, LockMode::Write)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RuleViolation {
    R1Exclusion,
    R2SleepWithoutReason,
    R3NotFcfs,
    R4ReaderWaited,
    R5BusyWait,
    R6NotQuietWhenFree,
    Protocol(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    None,
    BreakR1GrantImmediately,
    BreakR2DropWake,
    BreakR3SkipQueueOnRead,
    BreakR4SecondReaderCallsWait,
    BreakR5SpinForever,
    BreakR6WakeWhenFree,
}

#[derive(Clone, Debug)]
struct FaultyMachine {
    inner: Machine,
    fault: Fault,
    in_lock: bool,
    read_count: usize,
    spin_count: usize,
    injected_wake: bool,
}

impl FaultyMachine {
    fn new(fault: Fault) -> Self {
        Self {
            inner: Machine::new(),
            fault,
            in_lock: false,
            read_count: 0,
            spin_count: 0,
            injected_wake: false,
        }
    }

    fn answer(&mut self, line: &str) -> String {
        if line == "lock_read" {
            self.in_lock = true;
            self.read_count += 1;
            self.spin_count = 0;
            self.injected_wake = false;
        } else if line == "lock_write" {
            self.in_lock = true;
            self.spin_count = 0;
            self.injected_wake = false;
        } else if line == "unlock" {
            self.in_lock = false;
            self.spin_count = 0;
            self.injected_wake = false;
        }

        match self.fault {
            Fault::None => self.inner.answer(line),
            Fault::BreakR1GrantImmediately => {
                if self.in_lock {
                    self.in_lock = false;
                    return "done".to_owned();
                }
                self.inner.answer(line)
            }
            Fault::BreakR2DropWake => {
                let out = self.inner.answer(line);
                if out.starts_with("wake ") {
                    "load 0".to_owned()
                } else {
                    out
                }
            }
            Fault::BreakR3SkipQueueOnRead => {
                if line == "lock_read" {
                    return "done".to_owned();
                }
                self.inner.answer(line)
            }
            Fault::BreakR4SecondReaderCallsWait => {
                if line == "lock_read" && self.read_count >= 1 {
                    return "wait 7 0".to_owned();
                }
                self.inner.answer(line)
            }
            Fault::BreakR5SpinForever => {
                if self.in_lock {
                    self.spin_count += 1;
                    return "load 0".to_owned();
                }
                self.inner.answer(line)
            }
            Fault::BreakR6WakeWhenFree => {
                if !self.injected_wake && (line == "lock_read" || line == "lock_write") {
                    self.injected_wake = true;
                    return "wake 7 1".to_owned();
                }
                self.inner.answer(line)
            }
        }
    }
}

#[derive(Clone, Debug)]
enum ThreadState {
    Idle {
        held: Option<LockMode>,
    },
    Running {
        req: ReqKind,
        next_input: String,
        cancelled: bool,
        quiet_eligible: bool,
        read_share_eligible: bool,
    },
    Sleeping {
        req: ReqKind,
        word: usize,
        cancelled: bool,
        quiet_eligible: bool,
        read_share_eligible: bool,
    },
}

#[derive(Clone, Debug)]
struct ThreadSlot {
    machine: FaultyMachine,
    state: ThreadState,
}

#[derive(Clone, Debug)]
struct World {
    mem: [u32; NUM_WORDS],
    threads: Vec<ThreadSlot>,
    fcfs: Vec<(usize, usize)>,
    last_stepped: Option<usize>,
    solo_steps: usize,
}

impl World {
    fn new(num_threads: usize, fault: Fault) -> Result<Self, RuleViolation> {
        let mut threads = Vec::with_capacity(num_threads);
        for idx in 0..num_threads {
            let mut machine = FaultyMachine::new(fault);
            let tid = idx + 1;
            let reply = machine.answer(&format!("thread {tid}"));
            if reply != "done" {
                return Err(RuleViolation::Protocol("thread init must return done"));
            }
            threads.push(ThreadSlot {
                machine,
                state: ThreadState::Idle { held: None },
            });
        }
        Ok(Self {
            mem: [0; NUM_WORDS],
            threads,
            fcfs: Vec::new(),
            last_stepped: None,
            solo_steps: 0,
        })
    }

    fn any_other_active_or_holding(&self, target: usize) -> bool {
        self.threads.iter().enumerate().any(|(i, slot)| {
            if i == target {
                return false;
            }
            match slot.state {
                ThreadState::Idle { held } => held.is_some(),
                ThreadState::Running { .. } | ThreadState::Sleeping { .. } => true,
            }
        })
    }

    fn any_writer_holding_or_locking(&self) -> bool {
        self.threads.iter().any(|slot| match slot.state {
            ThreadState::Idle {
                held: Some(LockMode::Write),
            }
            | ThreadState::Running {
                req: ReqKind::LockWrite | ReqKind::Unlock,
                ..
            }
            | ThreadState::Sleeping {
                req: ReqKind::LockWrite,
                ..
            } => true,
            ThreadState::Idle { .. }
            | ThreadState::Running { .. }
            | ThreadState::Sleeping { .. } => false,
        })
    }

    fn clear_quiet_on_others(&mut self, starter: usize) {
        for (i, slot) in self.threads.iter_mut().enumerate() {
            if i == starter {
                continue;
            }
            match &mut slot.state {
                ThreadState::Running { quiet_eligible, .. }
                | ThreadState::Sleeping { quiet_eligible, .. } => {
                    *quiet_eligible = false;
                }
                ThreadState::Idle { .. } => {}
            }
        }
    }

    fn clear_read_share_on_all(&mut self) {
        for slot in &mut self.threads {
            match &mut slot.state {
                ThreadState::Running {
                    read_share_eligible,
                    ..
                }
                | ThreadState::Sleeping {
                    read_share_eligible,
                    ..
                } => {
                    *read_share_eligible = false;
                }
                ThreadState::Idle { .. } => {}
            }
        }
    }

    fn start_request(&mut self, tid: usize, want_write: bool) -> bool {
        let Some(slot) = self.threads.get(tid) else {
            return false;
        };
        let ThreadState::Idle { held } = slot.state else {
            return false;
        };
        let req = if held.is_some() {
            ReqKind::Unlock
        } else if want_write {
            ReqKind::LockWrite
        } else {
            ReqKind::LockRead
        };

        let quiet_eligible = !self.any_other_active_or_holding(tid);
        let read_share_eligible = req == ReqKind::LockRead && !self.any_writer_holding_or_locking();

        self.clear_quiet_on_others(tid);
        if req == ReqKind::LockWrite {
            self.clear_read_share_on_all();
        }

        if let Some(mode_b) = req.lock_mode() {
            for (other, other_slot) in self.threads.iter().enumerate() {
                if other == tid {
                    continue;
                }
                if let ThreadState::Sleeping {
                    req: other_req,
                    cancelled: false,
                    ..
                } = other_slot.state
                    && let Some(mode_a) = other_req.lock_mode()
                    && conflicts(mode_a, mode_b)
                {
                    self.fcfs.push((other, tid));
                }
            }
        }

        if let Some(slot_mut) = self.threads.get_mut(tid) {
            slot_mut.state = ThreadState::Running {
                req,
                next_input: req.as_str().to_owned(),
                cancelled: false,
                quiet_eligible,
                read_share_eligible,
            };
        }
        self.last_stepped = None;
        self.solo_steps = 0;
        true
    }

    fn step_thread(&mut self, tid: usize, wake_pick: usize) -> Result<bool, RuleViolation> {
        let Some(slot) = self.threads.get_mut(tid) else {
            return Ok(false);
        };
        let ThreadState::Running {
            req,
            next_input,
            cancelled,
            quiet_eligible,
            read_share_eligible,
        } = &slot.state
        else {
            return Ok(false);
        };
        let req = *req;
        let input = next_input.clone();
        let cancelled = *cancelled;
        let quiet_eligible = *quiet_eligible;
        let read_share_eligible = *read_share_eligible;

        if self.last_stepped == Some(tid) {
            self.solo_steps += 1;
            if self.solo_steps > MAX_SOLO_STEPS {
                return Err(RuleViolation::R5BusyWait);
            }
        } else {
            self.last_stepped = Some(tid);
            self.solo_steps = 1;
        }

        let out = slot.machine.answer(&input);
        let mut parts = out.split_whitespace();
        let Some(cmd) = parts.next() else {
            return Err(RuleViolation::Protocol("empty output"));
        };

        match cmd {
            "load" => {
                let w = parse_word(parts.next())?;
                let val = *self
                    .mem
                    .get(w)
                    .ok_or(RuleViolation::Protocol("word out of bounds"))?;
                if let Some(s) = self.threads.get_mut(tid) {
                    s.state = ThreadState::Running {
                        req,
                        next_input: val.to_string(),
                        cancelled,
                        quiet_eligible,
                        read_share_eligible,
                    };
                }
            }
            "store" => {
                let w = parse_word(parts.next())?;
                let v = parse_val(parts.next())?;
                if let Some(cell) = self.mem.get_mut(w) {
                    *cell = v;
                } else {
                    return Err(RuleViolation::Protocol("word out of bounds"));
                }
                if let Some(s) = self.threads.get_mut(tid) {
                    s.state = ThreadState::Running {
                        req,
                        next_input: "ok".to_owned(),
                        cancelled,
                        quiet_eligible,
                        read_share_eligible,
                    };
                }
            }
            "cas" => {
                let w = parse_word(parts.next())?;
                let old = parse_val(parts.next())?;
                let new = parse_val(parts.next())?;
                let seen = if let Some(cell) = self.mem.get_mut(w) {
                    let prev = *cell;
                    if prev == old {
                        *cell = new;
                    }
                    prev
                } else {
                    return Err(RuleViolation::Protocol("word out of bounds"));
                };
                if let Some(s) = self.threads.get_mut(tid) {
                    s.state = ThreadState::Running {
                        req,
                        next_input: seen.to_string(),
                        cancelled,
                        quiet_eligible,
                        read_share_eligible,
                    };
                }
            }
            "add" => {
                let w = parse_word(parts.next())?;
                let d = parse_val(parts.next())?;
                let seen = if let Some(cell) = self.mem.get_mut(w) {
                    let prev = *cell;
                    *cell = prev.wrapping_add(d);
                    prev
                } else {
                    return Err(RuleViolation::Protocol("word out of bounds"));
                };
                if let Some(s) = self.threads.get_mut(tid) {
                    s.state = ThreadState::Running {
                        req,
                        next_input: seen.to_string(),
                        cancelled,
                        quiet_eligible,
                        read_share_eligible,
                    };
                }
            }
            "wait" => {
                if cancelled {
                    return Err(RuleViolation::Protocol("wait after cancel"));
                }
                if quiet_eligible {
                    return Err(RuleViolation::R6NotQuietWhenFree);
                }
                if read_share_eligible {
                    return Err(RuleViolation::R4ReaderWaited);
                }
                let w = parse_word(parts.next())?;
                let v = parse_val(parts.next())?;
                let cur = *self
                    .mem
                    .get(w)
                    .ok_or(RuleViolation::Protocol("word out of bounds"))?;
                if cur == v {
                    if let Some(s) = self.threads.get_mut(tid) {
                        s.state = ThreadState::Sleeping {
                            req,
                            word: w,
                            cancelled,
                            quiet_eligible,
                            read_share_eligible,
                        };
                    }
                    self.last_stepped = None;
                    self.solo_steps = 0;
                    self.check_r2()?;
                } else if let Some(s) = self.threads.get_mut(tid) {
                    s.state = ThreadState::Running {
                        req,
                        next_input: "stale".to_owned(),
                        cancelled,
                        quiet_eligible,
                        read_share_eligible,
                    };
                }
            }
            "wake" => {
                if quiet_eligible {
                    return Err(RuleViolation::R6NotQuietWhenFree);
                }
                let w = parse_word(parts.next())?;
                let n = parse_val(parts.next())?;
                let mut sleepers: Vec<usize> = self
                    .threads
                    .iter()
                    .enumerate()
                    .filter_map(|(i, s)| match s.state {
                        ThreadState::Sleeping { word, .. } if word == w => Some(i),
                        ThreadState::Idle { .. }
                        | ThreadState::Running { .. }
                        | ThreadState::Sleeping { .. } => None,
                    })
                    .collect();
                let mut woken = 0_u32;
                let limit = usize::try_from(n).unwrap_or(usize::MAX);
                while !sleepers.is_empty() && usize::try_from(woken).unwrap_or(usize::MAX) < limit {
                    let pick_idx = wake_pick % sleepers.len();
                    let target = sleepers.remove(pick_idx);
                    if let Some(s) = self.threads.get_mut(target)
                        && let ThreadState::Sleeping {
                            req: s_req,
                            cancelled: s_cancelled,
                            quiet_eligible: s_quiet,
                            read_share_eligible: s_read_share,
                            ..
                        } = s.state
                    {
                        s.state = ThreadState::Running {
                            req: s_req,
                            next_input: "woke".to_owned(),
                            cancelled: s_cancelled,
                            quiet_eligible: s_quiet,
                            read_share_eligible: s_read_share,
                        };
                        woken += 1;
                    }
                }
                if let Some(s) = self.threads.get_mut(tid) {
                    s.state = ThreadState::Running {
                        req,
                        next_input: woken.to_string(),
                        cancelled,
                        quiet_eligible,
                        read_share_eligible,
                    };
                }
            }
            "done" => {
                let new_held = req.lock_mode();
                if let Some(mode) = new_held {
                    if self.fcfs.iter().any(|&(_, b)| b == tid) {
                        return Err(RuleViolation::R3NotFcfs);
                    }
                    self.fcfs.retain(|&(a, _)| a != tid);
                    self.check_r1_on_acquire(tid, mode)?;
                }
                if let Some(s) = self.threads.get_mut(tid) {
                    s.state = ThreadState::Idle { held: new_held };
                }
                self.last_stepped = None;
                self.solo_steps = 0;
                self.check_r2()?;
            }
            "gave_up" => {
                if !cancelled {
                    return Err(RuleViolation::Protocol("gave_up without cancel"));
                }
                self.fcfs.retain(|&(_, b)| b != tid);
                if let Some(s) = self.threads.get_mut(tid) {
                    s.state = ThreadState::Idle { held: None };
                }
                self.last_stepped = None;
                self.solo_steps = 0;
                self.check_r2()?;
            }
            _ => return Err(RuleViolation::Protocol("unknown command")),
        }

        Ok(true)
    }

    fn spurious_wake(&mut self, tid: usize) -> bool {
        let Some(slot) = self.threads.get_mut(tid) else {
            return false;
        };
        if let ThreadState::Sleeping {
            req,
            cancelled,
            quiet_eligible,
            read_share_eligible,
            ..
        } = slot.state
        {
            slot.state = ThreadState::Running {
                req,
                next_input: "woke".to_owned(),
                cancelled,
                quiet_eligible,
                read_share_eligible,
            };
            true
        } else {
            false
        }
    }

    fn cancel_sleeper(&mut self, tid: usize) -> bool {
        let Some(slot) = self.threads.get_mut(tid) else {
            return false;
        };
        if let ThreadState::Sleeping {
            req,
            quiet_eligible,
            read_share_eligible,
            ..
        } = slot.state
        {
            slot.state = ThreadState::Running {
                req,
                next_input: "cancel".to_owned(),
                cancelled: true,
                quiet_eligible,
                read_share_eligible,
            };
            self.fcfs.retain(|&(a, _)| a != tid);
            true
        } else {
            false
        }
    }

    fn check_r1_on_acquire(&self, tid: usize, mode: LockMode) -> Result<(), RuleViolation> {
        for (i, slot) in self.threads.iter().enumerate() {
            if i == tid {
                continue;
            }
            if let ThreadState::Idle { held: Some(other) } = slot.state
                && conflicts(mode, other)
            {
                return Err(RuleViolation::R1Exclusion);
            }
        }
        Ok(())
    }

    fn check_r2(&self) -> Result<(), RuleViolation> {
        let any_running = self
            .threads
            .iter()
            .any(|s| matches!(s.state, ThreadState::Running { .. }));
        if any_running {
            return Ok(());
        }
        let mut sleepers = Vec::new();
        let mut holders = Vec::new();
        for slot in &self.threads {
            match slot.state {
                ThreadState::Sleeping { req, .. } => {
                    if let Some(m) = req.lock_mode() {
                        sleepers.push(m);
                    }
                }
                ThreadState::Idle { held: Some(m) } => {
                    holders.push(m);
                }
                ThreadState::Idle { held: None } | ThreadState::Running { .. } => {}
            }
        }
        if sleepers.is_empty() {
            return Ok(());
        }
        let has_conflicting_pair = sleepers
            .iter()
            .any(|&s| holders.iter().any(|&h| conflicts(s, h)));
        if has_conflicting_pair {
            Ok(())
        } else {
            Err(RuleViolation::R2SleepWithoutReason)
        }
    }

    fn run_solo_to_rest(&mut self, tid: usize) -> Result<(), RuleViolation> {
        self.last_stepped = None;
        self.solo_steps = 0;
        for _ in 0..=MAX_SOLO_STEPS {
            let is_running = self
                .threads
                .get(tid)
                .is_some_and(|s| matches!(s.state, ThreadState::Running { .. }));
            if !is_running {
                return Ok(());
            }
            self.step_thread(tid, 0)?;
        }
        Err(RuleViolation::R5BusyWait)
    }
}

fn parse_word(tok: Option<&str>) -> Result<usize, RuleViolation> {
    let w = tok
        .and_then(|s| s.parse::<usize>().ok())
        .ok_or(RuleViolation::Protocol("invalid word"))?;
    if w < NUM_WORDS {
        Ok(w)
    } else {
        Err(RuleViolation::Protocol("word out of bounds"))
    }
}

fn parse_val(tok: Option<&str>) -> Result<u32, RuleViolation> {
    tok.and_then(|s| s.parse::<u32>().ok())
        .ok_or(RuleViolation::Protocol("invalid u32"))
}

#[derive(Clone, Copy, Debug)]
enum Action {
    StartRead(usize),
    StartWrite(usize),
    Step(usize, usize),
    SpuriousWake(usize),
    Cancel(usize),
    SoloProgress(usize),
}

fn run_actions(
    num_threads: usize,
    fault: Fault,
    actions: &[Action],
) -> Result<World, RuleViolation> {
    let mut world = World::new(num_threads, fault)?;
    for &action in actions {
        match action {
            Action::StartRead(t) => {
                world.start_request(t % num_threads, false);
            }
            Action::StartWrite(t) => {
                world.start_request(t % num_threads, true);
            }
            Action::Step(t, pick) => {
                world.step_thread(t % num_threads, pick)?;
            }
            Action::SpuriousWake(t) => {
                world.spurious_wake(t % num_threads);
            }
            Action::Cancel(t) => {
                world.cancel_sleeper(t % num_threads);
            }
            Action::SoloProgress(t) => {
                world.run_solo_to_rest(t % num_threads)?;
            }
        }
    }
    for t in 0..num_threads {
        world.run_solo_to_rest(t)?;
    }
    world.check_r2()?;
    Ok(world)
}

fn action_strategy() -> impl Strategy<Value = Vec<Action>> {
    let act = prop_oneof![
        3 => (0..NUM_THREADS).prop_map(Action::StartRead),
        3 => (0..NUM_THREADS).prop_map(Action::StartWrite),
        12 => (0..NUM_THREADS, 0..NUM_THREADS).prop_map(|(t, p)| Action::Step(t, p)),
        2 => (0..NUM_THREADS).prop_map(Action::SpuriousWake),
        3 => (0..NUM_THREADS).prop_map(Action::Cancel),
        1 => (0..NUM_THREADS).prop_map(Action::SoloProgress),
    ];
    prop::collection::vec(act, 1..250)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1500))]

    #[test]
    fn random_schedules_satisfy_all_rules(actions in action_strategy()) {
        let res = run_actions(NUM_THREADS, Fault::None, &actions);
        prop_assert_eq!(res.err(), None);
    }
}

#[test]
fn check_catches_r1_exclusion() {
    let actions = [
        Action::StartWrite(0),
        Action::SoloProgress(0),
        Action::StartWrite(1),
        Action::SoloProgress(1),
    ];
    assert_eq!(
        run_actions(2, Fault::BreakR1GrantImmediately, &actions).err(),
        Some(RuleViolation::R1Exclusion)
    );
}

#[test]
fn check_catches_r2_sleep_without_reason() {
    let actions = [
        Action::StartWrite(0),
        Action::SoloProgress(0),
        Action::StartWrite(1),
        Action::SoloProgress(1),
        Action::StartRead(0),
        Action::SoloProgress(0),
    ];
    assert_eq!(
        run_actions(2, Fault::BreakR2DropWake, &actions).err(),
        Some(RuleViolation::R2SleepWithoutReason)
    );
}

#[test]
fn check_catches_r3_fcfs() {
    let mut world = World::new(3, Fault::None).ok();
    if let Some(ref mut w) = world {
        let _ = w.start_request(0, false);
        let _ = w.run_solo_to_rest(0);
        let _ = w.start_request(1, true);
        let _ = w.run_solo_to_rest(1);
        if let Some(slot) = w.threads.get_mut(2) {
            slot.machine.fault = Fault::BreakR3SkipQueueOnRead;
        }
        let _ = w.start_request(2, false);
        assert_eq!(w.run_solo_to_rest(2).err(), Some(RuleViolation::R3NotFcfs));
    }
    assert!(world.is_some());
}

#[test]
fn check_catches_r4_readers_share() {
    let mut world = World::new(2, Fault::None).ok();
    if let Some(ref mut w) = world {
        let _ = w.start_request(0, false);
        let _ = w.run_solo_to_rest(0);
        if let Some(slot) = w.threads.get_mut(1) {
            slot.machine.fault = Fault::BreakR4SecondReaderCallsWait;
        }
        let _ = w.start_request(1, false);
        assert_eq!(
            w.run_solo_to_rest(1).err(),
            Some(RuleViolation::R4ReaderWaited)
        );
    }
    assert!(world.is_some());
}

#[test]
fn check_catches_r5_busy_wait() {
    let actions = [Action::StartWrite(0), Action::SoloProgress(0)];
    assert_eq!(
        run_actions(1, Fault::BreakR5SpinForever, &actions).err(),
        Some(RuleViolation::R5BusyWait)
    );
}

#[test]
fn check_catches_r6_quiet_when_free() {
    let actions = [Action::StartRead(0), Action::SoloProgress(0)];
    assert_eq!(
        run_actions(1, Fault::BreakR6WakeWhenFree, &actions).err(),
        Some(RuleViolation::R6NotQuietWhenFree)
    );
}
