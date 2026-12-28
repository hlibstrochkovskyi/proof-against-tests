#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ThreadId {
    T1,
    T2,
    T3,
    T4,
    T5,
    T6,
}

impl ThreadId {
    fn from_str_token(token: &str) -> Option<Self> {
        match token {
            "1" => Some(Self::T1),
            "2" => Some(Self::T2),
            "3" => Some(Self::T3),
            "4" => Some(Self::T4),
            "5" => Some(Self::T5),
            "6" => Some(Self::T6),
            _ => None,
        }
    }

    fn from_u32(value: u32) -> Option<Self> {
        match value {
            1 => Some(Self::T1),
            2 => Some(Self::T2),
            3 => Some(Self::T3),
            4 => Some(Self::T4),
            5 => Some(Self::T5),
            6 => Some(Self::T6),
            _ => None,
        }
    }

    fn word(self) -> u8 {
        match self {
            Self::T1 => 1,
            Self::T2 => 2,
            Self::T3 => 3,
            Self::T4 => 4,
            Self::T5 => 5,
            Self::T6 => 6,
        }
    }

    fn as_u32(self) -> u32 {
        match self {
            Self::T1 => 1,
            Self::T2 => 2,
            Self::T3 => 3,
            Self::T4 => 4,
            Self::T5 => 5,
            Self::T6 => 6,
        }
    }

    fn bit(self) -> u8 {
        match self {
            Self::T1 => 1 << 0,
            Self::T2 => 1 << 1,
            Self::T3 => 1 << 2,
            Self::T4 => 1 << 3,
            Self::T5 => 1 << 4,
            Self::T6 => 1 << 5,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Mode {
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ThreadSet(u8);

impl ThreadSet {
    const EMPTY: Self = Self(0);

    fn is_empty(self) -> bool {
        self.0 == 0
    }

    fn contains(self, tid: ThreadId) -> bool {
        (self.0 & tid.bit()) != 0
    }

    fn insert(&mut self, tid: ThreadId) {
        self.0 |= tid.bit();
    }

    fn remove(&mut self, tid: ThreadId) {
        self.0 &= !tid.bit();
    }

    fn pop_first(&mut self) -> Option<ThreadId> {
        let candidates = [
            ThreadId::T1,
            ThreadId::T2,
            ThreadId::T3,
            ThreadId::T4,
            ThreadId::T5,
            ThreadId::T6,
        ];
        for tid in candidates {
            if self.contains(tid) {
                self.remove(tid);
                return Some(tid);
            }
        }
        None
    }

    fn encode(self) -> u32 {
        u32::from(self.0 & 0x3F)
    }

    fn decode(bits: u32) -> Self {
        let mut set = Self::EMPTY;
        if (bits & (1 << 0)) != 0 {
            set.insert(ThreadId::T1);
        }
        if (bits & (1 << 1)) != 0 {
            set.insert(ThreadId::T2);
        }
        if (bits & (1 << 2)) != 0 {
            set.insert(ThreadId::T3);
        }
        if (bits & (1 << 3)) != 0 {
            set.insert(ThreadId::T4);
        }
        if (bits & (1 << 4)) != 0 {
            set.insert(ThreadId::T5);
        }
        if (bits & (1 << 5)) != 0 {
            set.insert(ThreadId::T6);
        }
        set
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct QueueEntry {
    tid: ThreadId,
    mode: Mode,
}

enum DecodedSlot {
    Empty,
    Entry(QueueEntry),
}

impl QueueEntry {
    fn encode(self) -> u32 {
        let mode_bit = match self.mode {
            Mode::Read => 0,
            Mode::Write => 8,
        };
        mode_bit | self.tid.as_u32()
    }

    fn decode(nibble: u32) -> Option<DecodedSlot> {
        if nibble == 0 {
            return Some(DecodedSlot::Empty);
        }
        let mode = if (nibble & 8) == 0 {
            Mode::Read
        } else {
            Mode::Write
        };
        let tid = ThreadId::from_u32(nibble & 7)?;
        Some(DecodedSlot::Entry(Self { tid, mode }))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct WaitQueue {
    slots: [Option<QueueEntry>; 6],
}

impl WaitQueue {
    fn is_empty(self) -> bool {
        let [s0, ..] = self.slots;
        s0.is_none()
    }

    fn front(self) -> Option<QueueEntry> {
        let [s0, ..] = self.slots;
        s0
    }

    fn pop_front(&mut self) -> Option<QueueEntry> {
        let [s0, s1, s2, s3, s4, s5] = self.slots;
        self.slots = [s1, s2, s3, s4, s5, None];
        s0
    }

    fn push_back(&mut self, entry: QueueEntry) -> bool {
        let [s0, s1, s2, s3, s4, s5] = self.slots;
        let next = if s0.is_none() {
            [Some(entry), None, None, None, None, None]
        } else if s1.is_none() {
            [s0, Some(entry), None, None, None, None]
        } else if s2.is_none() {
            [s0, s1, Some(entry), None, None, None]
        } else if s3.is_none() {
            [s0, s1, s2, Some(entry), None, None]
        } else if s4.is_none() {
            [s0, s1, s2, s3, Some(entry), None]
        } else if s5.is_none() {
            [s0, s1, s2, s3, s4, Some(entry)]
        } else {
            return false;
        };
        self.slots = next;
        true
    }

    fn remove(&mut self, tid: ThreadId) {
        let mut out = Self { slots: [None; 6] };
        for entry in self.slots.into_iter().flatten() {
            if entry.tid != tid {
                out.push_back(entry);
            }
        }
        *self = out;
    }

    fn encode(self) -> u32 {
        let [s0, s1, s2, s3, s4, s5] = self.slots;
        let e0 = s0.map_or(0, QueueEntry::encode);
        let e1 = s1.map_or(0, QueueEntry::encode);
        let e2 = s2.map_or(0, QueueEntry::encode);
        let e3 = s3.map_or(0, QueueEntry::encode);
        let e4 = s4.map_or(0, QueueEntry::encode);
        let e5 = s5.map_or(0, QueueEntry::encode);
        e0 | (e1 << 4) | (e2 << 8) | (e3 << 12) | (e4 << 16) | (e5 << 20)
    }

    fn decode(raw: u32) -> Option<Self> {
        let to_opt = |d: DecodedSlot| match d {
            DecodedSlot::Empty => None,
            DecodedSlot::Entry(e) => Some(e),
        };
        let s0 = to_opt(QueueEntry::decode(raw & 0xF)?);
        let s1 = to_opt(QueueEntry::decode((raw >> 4) & 0xF)?);
        let s2 = to_opt(QueueEntry::decode((raw >> 8) & 0xF)?);
        let s3 = to_opt(QueueEntry::decode((raw >> 12) & 0xF)?);
        let s4 = to_opt(QueueEntry::decode((raw >> 16) & 0xF)?);
        let s5 = to_opt(QueueEntry::decode((raw >> 20) & 0xF)?);
        let slots = [s0, s1, s2, s3, s4, s5];
        let mut seen_none = false;
        for slot in slots {
            if slot.is_none() {
                seen_none = true;
            } else if seen_none {
                return None;
            }
        }
        Some(Self { slots })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct LockState {
    mode: Mode,
    holders: ThreadSet,
    queue: WaitQueue,
}

impl LockState {
    fn encode(self) -> u32 {
        let mode_bit = match self.mode {
            Mode::Read => 0,
            Mode::Write => 1 << 30,
        };
        mode_bit | (self.holders.encode() << 24) | self.queue.encode()
    }

    fn decode(raw: u32) -> Option<Self> {
        let queue = WaitQueue::decode(raw & 0x00FF_FFFF)?;
        let holders = ThreadSet::decode((raw >> 24) & 0x3F);
        let mode = if (raw & (1 << 30)) == 0 {
            Mode::Read
        } else {
            Mode::Write
        };
        Some(Self {
            mode,
            holders,
            queue,
        })
    }

    fn can_acquire_directly(self, mode: Mode) -> bool {
        match mode {
            Mode::Read => self.mode == Mode::Read && self.queue.is_empty(),
            Mode::Write => {
                self.mode == Mode::Read && self.holders.is_empty() && self.queue.is_empty()
            }
        }
    }
}

fn grant(mut state: LockState) -> (LockState, ThreadSet) {
    let mut granted = ThreadSet::EMPTY;
    if state.mode == Mode::Write {
        return (state, granted);
    }
    let Some(first) = state.queue.front() else {
        return (state, granted);
    };
    match first.mode {
        Mode::Write => {
            if state.holders.is_empty() {
                state.queue.pop_front();
                state.mode = Mode::Write;
                state.holders.insert(first.tid);
                granted.insert(first.tid);
            }
        }
        Mode::Read => {
            while let Some(entry) = state.queue.front() {
                match entry.mode {
                    Mode::Read => {
                        state.queue.pop_front();
                        state.holders.insert(entry.tid);
                        granted.insert(entry.tid);
                    }
                    Mode::Write => break,
                }
            }
        }
    }
    (state, granted)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum WaitOutcome {
    Stale,
    Woke,
    Cancel,
}

impl WaitOutcome {
    fn parse(line: &str) -> Option<Self> {
        match line {
            "stale" => Some(Self::Stale),
            "woke" => Some(Self::Woke),
            "cancel" => Some(Self::Cancel),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Request {
    LockRead,
    LockWrite,
    Unlock,
}

impl Request {
    fn parse(line: &str) -> Option<Self> {
        match line {
            "lock_read" => Some(Self::LockRead),
            "lock_write" => Some(Self::LockWrite),
            "unlock" => Some(Self::Unlock),
            _ => None,
        }
    }
}

fn parse_thread_request(line: &str) -> Option<ThreadId> {
    let rest = line.strip_prefix("thread ")?;
    ThreadId::from_str_token(rest)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum NotifyStep {
    AfterAdd,
    AfterWake,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum FinishKind {
    Done,
    GaveUp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum AcqStep {
    LoadState { seq: Option<u32> },
    LoadSeq { state_raw: u32 },
    CasAcquire { expected: u32 },
    CasEnqueue { expected: u32, seq: u32 },
    Wait,
    WaitLoadSeq,
    WaitLoadState { seq: u32 },
    CancelLoadState,
    CancelCas { expected: u32, notify: ThreadSet },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum UnlockStep {
    AfterLoadState,
    AfterCas { expected: u32, notify: ThreadSet },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Phase {
    #[default]
    Unregistered,
    Idle {
        tid: ThreadId,
    },
    Acquiring {
        tid: ThreadId,
        mode: Mode,
        step: AcqStep,
    },
    Holding {
        tid: ThreadId,
        mode: Mode,
    },
    Unlocking {
        tid: ThreadId,
        mode: Mode,
        step: UnlockStep,
    },
    Notifying {
        tid: ThreadId,
        remaining: ThreadSet,
        target: ThreadId,
        step: NotifyStep,
        finish: FinishKind,
    },
}

fn fmt_load(word: u8) -> String {
    format!("load {word}")
}

fn fmt_cas(word: u8, expected: u32, desired: u32) -> String {
    format!("cas {word} {expected} {desired}")
}

fn fmt_add(word: u8, delta: u32) -> String {
    format!("add {word} {delta}")
}

fn fmt_wait(word: u8, expected: u32) -> String {
    format!("wait {word} {expected}")
}

fn fmt_wake(word: u8, count: u32) -> String {
    format!("wake {word} {count}")
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Machine {
    phase: Phase,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        match self.phase {
            Phase::Unregistered => self.handle_unregistered(line),
            Phase::Idle { tid } => self.handle_idle(tid, line),
            Phase::Holding { tid, mode } => self.handle_holding(tid, mode, line),
            Phase::Acquiring { tid, mode, step } => self.handle_acquiring(tid, mode, step, line),
            Phase::Unlocking { tid, mode, step } => self.handle_unlocking(tid, mode, step, line),
            Phase::Notifying {
                tid,
                remaining,
                target,
                step,
                finish,
            } => self.handle_notifying(tid, remaining, target, step, finish),
        }
    }

    fn handle_unregistered(&mut self, line: &str) -> String {
        if let Some(tid) = parse_thread_request(line) {
            self.phase = Phase::Idle { tid };
        }
        "done".to_owned()
    }

    fn handle_idle(&mut self, tid: ThreadId, line: &str) -> String {
        let mode = match Request::parse(line) {
            Some(Request::LockRead) => Mode::Read,
            Some(Request::LockWrite) => Mode::Write,
            Some(Request::Unlock) | None => return "done".to_owned(),
        };
        self.phase = Phase::Acquiring {
            tid,
            mode,
            step: AcqStep::LoadState { seq: None },
        };
        fmt_load(0)
    }

    fn handle_holding(&mut self, tid: ThreadId, mode: Mode, line: &str) -> String {
        match Request::parse(line) {
            Some(Request::Unlock) => {
                self.phase = Phase::Unlocking {
                    tid,
                    mode,
                    step: UnlockStep::AfterLoadState,
                };
                fmt_load(0)
            }
            Some(Request::LockRead | Request::LockWrite) | None => "done".to_owned(),
        }
    }

    fn handle_acquiring(&mut self, tid: ThreadId, mode: Mode, step: AcqStep, line: &str) -> String {
        match step {
            AcqStep::LoadState { seq } => {
                let Some(raw) = line.parse::<u32>().ok() else {
                    return fmt_load(0);
                };
                self.decide_acquire_or_enqueue(tid, mode, raw, seq)
            }
            AcqStep::LoadSeq { state_raw } => {
                let Some(seq) = line.parse::<u32>().ok() else {
                    return fmt_load(tid.word());
                };
                self.try_enqueue(tid, mode, state_raw, seq)
            }
            AcqStep::CasAcquire { expected } => {
                let Some(seen) = line.parse::<u32>().ok() else {
                    return fmt_load(0);
                };
                if seen == expected {
                    self.phase = Phase::Holding { tid, mode };
                    "done".to_owned()
                } else {
                    self.decide_acquire_or_enqueue(tid, mode, seen, None)
                }
            }
            AcqStep::CasEnqueue { expected, seq } => {
                let Some(seen) = line.parse::<u32>().ok() else {
                    return fmt_load(0);
                };
                if seen == expected {
                    self.phase = Phase::Acquiring {
                        tid,
                        mode,
                        step: AcqStep::Wait,
                    };
                    fmt_wait(tid.word(), seq)
                } else {
                    self.decide_acquire_or_enqueue(tid, mode, seen, Some(seq))
                }
            }
            AcqStep::Wait => match WaitOutcome::parse(line) {
                Some(WaitOutcome::Stale | WaitOutcome::Woke) | None => {
                    self.phase = Phase::Acquiring {
                        tid,
                        mode,
                        step: AcqStep::WaitLoadSeq,
                    };
                    fmt_load(tid.word())
                }
                Some(WaitOutcome::Cancel) => {
                    self.phase = Phase::Acquiring {
                        tid,
                        mode,
                        step: AcqStep::CancelLoadState,
                    };
                    fmt_load(0)
                }
            },
            AcqStep::WaitLoadSeq => {
                let Some(seq) = line.parse::<u32>().ok() else {
                    return fmt_load(tid.word());
                };
                self.phase = Phase::Acquiring {
                    tid,
                    mode,
                    step: AcqStep::WaitLoadState { seq },
                };
                fmt_load(0)
            }
            AcqStep::WaitLoadState { seq } => {
                let Some(raw) = line.parse::<u32>().ok() else {
                    return fmt_load(0);
                };
                let Some(state) = LockState::decode(raw) else {
                    return fmt_load(0);
                };
                if state.holders.contains(tid) {
                    self.phase = Phase::Holding { tid, mode };
                    "done".to_owned()
                } else {
                    self.phase = Phase::Acquiring {
                        tid,
                        mode,
                        step: AcqStep::Wait,
                    };
                    fmt_wait(tid.word(), seq)
                }
            }
            AcqStep::CancelLoadState => {
                let Some(raw) = line.parse::<u32>().ok() else {
                    return fmt_load(0);
                };
                self.try_cancel(tid, mode, raw)
            }
            AcqStep::CancelCas { expected, notify } => {
                let Some(seen) = line.parse::<u32>().ok() else {
                    return fmt_load(0);
                };
                if seen == expected {
                    self.start_notify_or_finish(tid, notify, FinishKind::GaveUp)
                } else {
                    self.try_cancel(tid, mode, seen)
                }
            }
        }
    }

    fn decide_acquire_or_enqueue(
        &mut self,
        tid: ThreadId,
        mode: Mode,
        raw: u32,
        seq: Option<u32>,
    ) -> String {
        let Some(mut state) = LockState::decode(raw) else {
            return fmt_load(0);
        };
        if state.can_acquire_directly(mode) {
            state.holders.insert(tid);
            if mode == Mode::Write {
                state.mode = Mode::Write;
            }
            self.phase = Phase::Acquiring {
                tid,
                mode,
                step: AcqStep::CasAcquire { expected: raw },
            };
            fmt_cas(0, raw, state.encode())
        } else if let Some(seq_val) = seq {
            self.try_enqueue(tid, mode, raw, seq_val)
        } else {
            self.phase = Phase::Acquiring {
                tid,
                mode,
                step: AcqStep::LoadSeq { state_raw: raw },
            };
            fmt_load(tid.word())
        }
    }

    fn try_enqueue(&mut self, tid: ThreadId, mode: Mode, raw: u32, seq: u32) -> String {
        let Some(mut state) = LockState::decode(raw) else {
            return fmt_load(0);
        };
        if state.can_acquire_directly(mode) {
            return self.decide_acquire_or_enqueue(tid, mode, raw, Some(seq));
        }
        if !state.queue.push_back(QueueEntry { tid, mode }) {
            self.phase = Phase::Acquiring {
                tid,
                mode,
                step: AcqStep::LoadState { seq: Some(seq) },
            };
            return fmt_load(0);
        }
        self.phase = Phase::Acquiring {
            tid,
            mode,
            step: AcqStep::CasEnqueue { expected: raw, seq },
        };
        fmt_cas(0, raw, state.encode())
    }

    fn try_cancel(&mut self, tid: ThreadId, mode: Mode, raw: u32) -> String {
        let Some(mut state) = LockState::decode(raw) else {
            return fmt_load(0);
        };
        if state.holders.contains(tid) {
            self.phase = Phase::Holding { tid, mode };
            return "done".to_owned();
        }
        state.queue.remove(tid);
        let (next, notify) = grant(state);
        self.phase = Phase::Acquiring {
            tid,
            mode,
            step: AcqStep::CancelCas {
                expected: raw,
                notify,
            },
        };
        fmt_cas(0, raw, next.encode())
    }

    fn handle_unlocking(
        &mut self,
        tid: ThreadId,
        mode: Mode,
        step: UnlockStep,
        line: &str,
    ) -> String {
        match step {
            UnlockStep::AfterLoadState => {
                let Some(raw) = line.parse::<u32>().ok() else {
                    return fmt_load(0);
                };
                self.try_unlock(tid, mode, raw)
            }
            UnlockStep::AfterCas { expected, notify } => {
                let Some(seen) = line.parse::<u32>().ok() else {
                    return fmt_load(0);
                };
                if seen == expected {
                    self.start_notify_or_finish(tid, notify, FinishKind::Done)
                } else {
                    self.try_unlock(tid, mode, seen)
                }
            }
        }
    }

    fn try_unlock(&mut self, tid: ThreadId, mode: Mode, raw: u32) -> String {
        let Some(mut state) = LockState::decode(raw) else {
            return fmt_load(0);
        };
        state.holders.remove(tid);
        if mode == Mode::Write {
            state.mode = Mode::Read;
        }
        let (next, notify) = grant(state);
        self.phase = Phase::Unlocking {
            tid,
            mode,
            step: UnlockStep::AfterCas {
                expected: raw,
                notify,
            },
        };
        fmt_cas(0, raw, next.encode())
    }

    fn start_notify_or_finish(
        &mut self,
        tid: ThreadId,
        mut notify: ThreadSet,
        finish: FinishKind,
    ) -> String {
        if let Some(target) = notify.pop_first() {
            self.phase = Phase::Notifying {
                tid,
                remaining: notify,
                target,
                step: NotifyStep::AfterAdd,
                finish,
            };
            fmt_add(target.word(), 1)
        } else {
            self.phase = Phase::Idle { tid };
            match finish {
                FinishKind::Done => "done".to_owned(),
                FinishKind::GaveUp => "gave_up".to_owned(),
            }
        }
    }

    fn handle_notifying(
        &mut self,
        tid: ThreadId,
        remaining: ThreadSet,
        target: ThreadId,
        step: NotifyStep,
        finish: FinishKind,
    ) -> String {
        match step {
            NotifyStep::AfterAdd => {
                self.phase = Phase::Notifying {
                    tid,
                    remaining,
                    target,
                    step: NotifyStep::AfterWake,
                    finish,
                };
                fmt_wake(target.word(), 1)
            }
            NotifyStep::AfterWake => self.start_notify_or_finish(tid, remaining, finish),
        }
    }
}
