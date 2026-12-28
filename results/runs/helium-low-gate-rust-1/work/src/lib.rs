use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ThreadId(u8);

impl ThreadId {
    pub fn from_u8(val: u8) -> Option<Self> {
        if (1..=6).contains(&val) {
            Some(Self(val))
        } else {
            None
        }
    }

    pub fn get(self) -> u8 {
        self.0
    }

    pub fn word(self) -> Word {
        Word(self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Word(u8);

impl Word {
    pub const STATE: Self = Self(0);

    pub fn get(self) -> u8 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Waiter {
    pub tid: ThreadId,
    pub kind: Kind,
}

impl Waiter {
    fn encode(self) -> u32 {
        let kind_bit = match self.kind {
            Kind::Read => 0,
            Kind::Write => 8,
        };
        kind_bit | u32::from(self.tid.get())
    }

    fn decode(bits: u32) -> Option<Self> {
        let tid_val = u8::try_from(bits & 7).ok()?;
        let tid = ThreadId::from_u8(tid_val)?;
        let kind = if (bits & 8) != 0 {
            Kind::Write
        } else {
            Kind::Read
        };
        Some(Self { tid, kind })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct LockState {
    pub readers: u8,
    pub writer: bool,
    pub len: u8,
    pub queue: [Option<Waiter>; 6],
}

impl LockState {
    pub fn decode(raw: u32) -> Self {
        let readers = u8::try_from(raw & 7).unwrap_or(0);
        let writer = (raw & 8) != 0;
        let len = u8::try_from((raw >> 4) & 7).unwrap_or(0).min(6);
        let mut queue = [None; 6];
        for (idx, slot) in queue.iter_mut().enumerate() {
            let idx_u8 = u8::try_from(idx).unwrap_or(6);
            if idx_u8 < len {
                let shift = 7 + idx_u8 * 4;
                *slot = Waiter::decode((raw >> shift) & 15);
            }
        }
        Self {
            readers,
            writer,
            len,
            queue,
        }
    }

    pub fn encode(self) -> u32 {
        let mut raw = u32::from(self.readers & 7);
        if self.writer {
            raw |= 8;
        }
        raw |= u32::from(self.len & 7) << 4;
        for (idx, slot) in self.queue.iter().enumerate() {
            if let Some(waiter) = slot {
                let idx_u8 = u8::try_from(idx).unwrap_or(0);
                let shift = 7 + idx_u8 * 4;
                raw |= waiter.encode() << shift;
            }
        }
        raw
    }

    pub fn contains(self, tid: ThreadId) -> bool {
        self.queue.iter().flatten().any(|w| w.tid == tid)
    }

    #[must_use]
    pub fn push(mut self, waiter: Waiter) -> Self {
        if self.contains(waiter.tid) {
            return self;
        }
        if let Some(slot) = self.queue.get_mut(usize::from(self.len)) {
            *slot = Some(waiter);
            self.len += 1;
        }
        self
    }

    #[must_use]
    pub fn remove(mut self, tid: ThreadId) -> Self {
        let mut new_queue = [None; 6];
        let mut out_idx = 0_usize;
        for waiter in self.queue.into_iter().flatten() {
            if waiter.tid != tid
                && let Some(slot) = new_queue.get_mut(out_idx)
            {
                *slot = Some(waiter);
                out_idx += 1;
            }
        }
        self.queue = new_queue;
        self.len = u8::try_from(out_idx).unwrap_or(0);
        self
    }

    pub fn grant_ready(mut self) -> (Self, WakeList) {
        let mut wakes = WakeList::default();
        if self.writer {
            return (self, wakes);
        }
        let Some(first) = self.queue.first().copied().flatten() else {
            return (self, wakes);
        };
        match first.kind {
            Kind::Write => {
                if self.readers == 0 {
                    self.writer = true;
                    self = self.remove(first.tid);
                    wakes.push(first.tid);
                }
            }
            Kind::Read => {
                let mut to_pop = [None; 6];
                let mut count = 0_usize;
                for waiter in self.queue.into_iter().flatten() {
                    match waiter.kind {
                        Kind::Read => {
                            if let Some(slot) = to_pop.get_mut(count) {
                                *slot = Some(waiter.tid);
                                count += 1;
                            }
                        }
                        Kind::Write => break,
                    }
                }
                for tid in to_pop.into_iter().flatten() {
                    self.readers += 1;
                    self = self.remove(tid);
                    wakes.push(tid);
                }
            }
        }
        (self, wakes)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct WakeList {
    tids: [Option<ThreadId>; 6],
    len: u8,
}

impl WakeList {
    fn push(&mut self, tid: ThreadId) {
        if let Some(slot) = self.tids.get_mut(usize::from(self.len)) {
            *slot = Some(tid);
            self.len += 1;
        }
    }

    fn pop(&mut self) -> Option<ThreadId> {
        if self.len == 0 {
            return None;
        }
        let first = self.tids.first().copied().flatten();
        let mut next = [None; 6];
        let mut out = 0_usize;
        for item in self.tids.into_iter().skip(1).flatten() {
            if let Some(slot) = next.get_mut(out) {
                *slot = Some(item);
                out += 1;
            }
        }
        self.tids = next;
        self.len -= 1;
        first
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Op {
    Load(Word),
    Store(Word, u32),
    Cas(Word, u32, u32),
    Add(Word, u32),
    Wait(Word, u32),
    Wake(Word, u32),
    Done,
    GaveUp,
}

impl fmt::Display for Op {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Load(w) => write!(f, "load {}", w.get()),
            Self::Store(w, v) => write!(f, "store {} {v}", w.get()),
            Self::Cas(w, old, new) => write!(f, "cas {} {old} {new}", w.get()),
            Self::Add(w, d) => write!(f, "add {} {d}", w.get()),
            Self::Wait(w, v) => write!(f, "wait {} {v}", w.get()),
            Self::Wake(w, n) => write!(f, "wake {} {n}", w.get()),
            Self::Done => write!(f, "done"),
            Self::GaveUp => write!(f, "gave_up"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum WaitResult {
    Stale,
    Woke,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Phase {
    Idle,
    LockLoad {
        kind: Kind,
    },
    LockCas {
        kind: Kind,
        expected: u32,
        enqueued: bool,
    },
    WaitLoadSeq {
        kind: Kind,
    },
    WaitCheckState {
        kind: Kind,
        seq: u32,
    },
    Waiting {
        kind: Kind,
    },
    CancelLoad {
        kind: Kind,
    },
    CancelCas {
        kind: Kind,
        expected: u32,
        wakes: WakeList,
    },
    UnlockLoad,
    UnlockCas {
        expected: u32,
        wakes: WakeList,
    },
    WakeAdd {
        tid: ThreadId,
        rest: WakeList,
        gave_up: bool,
    },
    WakeDo {
        tid: ThreadId,
        rest: WakeList,
        gave_up: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Machine {
    tid: Option<ThreadId>,
    holding: Option<Kind>,
    phase: Phase,
}

impl Default for Machine {
    fn default() -> Self {
        Self::new()
    }
}

impl Machine {
    pub fn new() -> Self {
        Self {
            tid: None,
            holding: None,
            phase: Phase::Idle,
        }
    }

    pub fn answer(&mut self, line: &str) -> String {
        self.step(line).to_string()
    }

    fn step(&mut self, line: &str) -> Op {
        let line = line.trim();
        match self.phase {
            Phase::Idle => self.handle_request(line),
            Phase::LockLoad { kind } => {
                let raw = line.parse::<u32>().unwrap_or(0);
                self.lock_try_cas(kind, raw)
            }
            Phase::LockCas {
                kind,
                expected,
                enqueued,
            } => {
                let seen = line.parse::<u32>().unwrap_or(0);
                if seen == expected {
                    if enqueued {
                        self.phase = Phase::WaitLoadSeq { kind };
                        self.load_seq()
                    } else {
                        self.holding = Some(kind);
                        self.phase = Phase::Idle;
                        Op::Done
                    }
                } else {
                    self.lock_try_cas(kind, seen)
                }
            }
            Phase::WaitLoadSeq { kind } => {
                let seq = line.parse::<u32>().unwrap_or(0);
                self.phase = Phase::WaitCheckState { kind, seq };
                Op::Load(Word::STATE)
            }
            Phase::WaitCheckState { kind, seq } => {
                let raw = line.parse::<u32>().unwrap_or(0);
                let state = LockState::decode(raw);
                if let Some(tid) = self.tid {
                    if state.contains(tid) {
                        self.phase = Phase::Waiting { kind };
                        Op::Wait(tid.word(), seq)
                    } else {
                        self.holding = Some(kind);
                        self.phase = Phase::Idle;
                        Op::Done
                    }
                } else {
                    self.phase = Phase::Idle;
                    Op::Done
                }
            }
            Phase::Waiting { kind } => match parse_wait_result(line) {
                WaitResult::Stale | WaitResult::Woke => {
                    self.phase = Phase::WaitLoadSeq { kind };
                    self.load_seq()
                }
                WaitResult::Cancel => {
                    self.phase = Phase::CancelLoad { kind };
                    Op::Load(Word::STATE)
                }
            },
            Phase::CancelLoad { kind } => {
                let raw = line.parse::<u32>().unwrap_or(0);
                self.cancel_try_cas(kind, raw)
            }
            Phase::CancelCas {
                kind,
                expected,
                wakes,
            } => {
                let seen = line.parse::<u32>().unwrap_or(0);
                if seen == expected {
                    self.start_wakes(wakes, true)
                } else {
                    self.cancel_try_cas(kind, seen)
                }
            }
            Phase::UnlockLoad => {
                let raw = line.parse::<u32>().unwrap_or(0);
                self.unlock_try_cas(raw)
            }
            Phase::UnlockCas { expected, wakes } => {
                let seen = line.parse::<u32>().unwrap_or(0);
                if seen == expected {
                    self.holding = None;
                    self.start_wakes(wakes, false)
                } else {
                    self.unlock_try_cas(seen)
                }
            }
            Phase::WakeAdd { tid, rest, gave_up } => {
                self.phase = Phase::WakeDo { tid, rest, gave_up };
                Op::Wake(tid.word(), 1)
            }
            Phase::WakeDo {
                tid: _,
                rest,
                gave_up,
            } => self.start_wakes(rest, gave_up),
        }
    }

    fn handle_request(&mut self, line: &str) -> Op {
        if let Some(rest) = line.strip_prefix("thread ") {
            if let Ok(val) = rest.parse::<u8>() {
                self.tid = ThreadId::from_u8(val);
            }
            Op::Done
        } else if line == "lock_read" {
            self.phase = Phase::LockLoad { kind: Kind::Read };
            Op::Load(Word::STATE)
        } else if line == "lock_write" {
            self.phase = Phase::LockLoad { kind: Kind::Write };
            Op::Load(Word::STATE)
        } else if line == "unlock" {
            self.phase = Phase::UnlockLoad;
            Op::Load(Word::STATE)
        } else {
            Op::Done
        }
    }

    fn lock_try_cas(&mut self, kind: Kind, raw: u32) -> Op {
        let mut state = LockState::decode(raw);
        let enqueued;
        match kind {
            Kind::Read => {
                if !state.writer && state.len == 0 {
                    state.readers += 1;
                    enqueued = false;
                } else if let Some(tid) = self.tid {
                    state = state.push(Waiter { tid, kind });
                    enqueued = true;
                } else {
                    enqueued = false;
                }
            }
            Kind::Write => {
                if !state.writer && state.readers == 0 && state.len == 0 {
                    state.writer = true;
                    enqueued = false;
                } else if let Some(tid) = self.tid {
                    state = state.push(Waiter { tid, kind });
                    enqueued = true;
                } else {
                    enqueued = false;
                }
            }
        }
        let next = state.encode();
        self.phase = Phase::LockCas {
            kind,
            expected: raw,
            enqueued,
        };
        Op::Cas(Word::STATE, raw, next)
    }

    fn load_seq(&self) -> Op {
        match self.tid {
            Some(tid) => Op::Load(tid.word()),
            None => Op::Done,
        }
    }

    fn cancel_try_cas(&mut self, kind: Kind, raw: u32) -> Op {
        let state = LockState::decode(raw);
        let Some(tid) = self.tid else {
            self.phase = Phase::Idle;
            return Op::GaveUp;
        };
        if !state.contains(tid) {
            self.holding = Some(kind);
            self.phase = Phase::Idle;
            return Op::Done;
        }
        let removed = state.remove(tid);
        let (granted, wakes) = removed.grant_ready();
        let next = granted.encode();
        self.phase = Phase::CancelCas {
            kind,
            expected: raw,
            wakes,
        };
        Op::Cas(Word::STATE, raw, next)
    }

    fn unlock_try_cas(&mut self, raw: u32) -> Op {
        let mut state = LockState::decode(raw);
        match self.holding {
            Some(Kind::Read) => {
                state.readers = state.readers.saturating_sub(1);
            }
            Some(Kind::Write) => {
                state.writer = false;
            }
            None => {}
        }
        let (granted, wakes) = state.grant_ready();
        let next = granted.encode();
        self.phase = Phase::UnlockCas {
            expected: raw,
            wakes,
        };
        Op::Cas(Word::STATE, raw, next)
    }

    fn start_wakes(&mut self, mut wakes: WakeList, gave_up: bool) -> Op {
        if let Some(tid) = wakes.pop() {
            self.phase = Phase::WakeAdd {
                tid,
                rest: wakes,
                gave_up,
            };
            Op::Add(tid.word(), 1)
        } else {
            self.phase = Phase::Idle;
            if gave_up { Op::GaveUp } else { Op::Done }
        }
    }
}

fn parse_wait_result(line: &str) -> WaitResult {
    match line {
        "stale" => WaitResult::Stale,
        "woke" => WaitResult::Woke,
        _ => WaitResult::Cancel,
    }
}
