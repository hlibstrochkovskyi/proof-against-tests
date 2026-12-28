use std::fmt;

const MAX_THREADS: usize = 6;
const WRITER_HELD: u32 = 7;
const HOLDER_MASK: u32 = 0b111;
const SLOT_BITS: u32 = 4;
const SLOT_MASK: u32 = 0b1111;
const MODE_BIT: u32 = 0b1000;
const TID_MASK: u32 = 0b0111;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ThreadId(u8);

impl ThreadId {
    pub fn from_u8(id: u8) -> Option<Self> {
        if (1..=6).contains(&id) {
            Some(Self(id))
        } else {
            None
        }
    }

    pub fn as_word(self) -> Word {
        Word(self.0)
    }

    fn as_u32(self) -> u32 {
        u32::from(self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Word(u8);

impl Word {
    pub const STATE: Self = Self(0);

    pub fn index(self) -> usize {
        usize::from(self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LockMode {
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Waiter {
    tid: ThreadId,
    mode: LockMode,
}

impl Waiter {
    fn encode(self) -> u32 {
        let mode = match self.mode {
            LockMode::Read => 0,
            LockMode::Write => MODE_BIT,
        };
        self.tid.as_u32() | mode
    }

    fn decode(bits: u32) -> Option<Self> {
        let raw_tid = u8::try_from(bits & TID_MASK).ok()?;
        let tid = ThreadId::from_u8(raw_tid)?;
        let mode = if (bits & MODE_BIT) != 0 {
            LockMode::Write
        } else {
            LockMode::Read
        };
        Some(Self { tid, mode })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Holder {
    Free,
    Readers(u8),
    Writer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct LockState {
    holder: Holder,
    queue: [Option<Waiter>; MAX_THREADS],
    len: usize,
}

impl LockState {
    fn decode(raw: u32) -> Self {
        let holder = match raw & HOLDER_MASK {
            0 => Holder::Free,
            WRITER_HELD => Holder::Writer,
            n => Holder::Readers(u8::try_from(n).unwrap_or(0)),
        };
        let mut queue = [None; MAX_THREADS];
        let mut len = 0;
        let mut shift = 3_u32;
        for slot in &mut queue {
            let bits = (raw >> shift) & SLOT_MASK;
            shift += SLOT_BITS;
            if let Some(waiter) = Waiter::decode(bits) {
                *slot = Some(waiter);
                len += 1;
            } else {
                break;
            }
        }
        Self { holder, queue, len }
    }

    fn encode(self) -> u32 {
        let mut raw = match self.holder {
            Holder::Free => 0,
            Holder::Readers(n) => u32::from(n),
            Holder::Writer => WRITER_HELD,
        };
        let mut shift = 3_u32;
        for slot in self.queue {
            if let Some(waiter) = slot {
                raw |= waiter.encode() << shift;
                shift += SLOT_BITS;
            } else {
                break;
            }
        }
        raw
    }

    fn contains(self, tid: ThreadId) -> bool {
        self.queue.iter().flatten().any(|w| w.tid == tid)
    }

    fn push(&mut self, waiter: Waiter) {
        if let Some(slot) = self.queue.get_mut(self.len) {
            *slot = Some(waiter);
            self.len += 1;
        }
    }

    fn remove(&mut self, tid: ThreadId) -> bool {
        let mut found = false;
        let mut new_queue = [None; MAX_THREADS];
        let mut new_len = 0;
        for w in self.queue.into_iter().flatten() {
            if !found && w.tid == tid {
                found = true;
            } else if let Some(dst) = new_queue.get_mut(new_len) {
                *dst = Some(w);
                new_len += 1;
            }
        }
        self.queue = new_queue;
        self.len = new_len;
        found
    }

    fn pop_front(&mut self) -> Option<Waiter> {
        let first = self.queue.first().copied().flatten()?;
        let mut new_queue = [None; MAX_THREADS];
        let mut new_len = 0;
        for slot in self.queue.iter().skip(1) {
            if let Some(w) = *slot
                && let Some(dst) = new_queue.get_mut(new_len)
            {
                *dst = Some(w);
                new_len += 1;
            }
        }
        self.queue = new_queue;
        self.len = new_len;
        Some(first)
    }

    fn front(self) -> Option<Waiter> {
        self.queue.first().copied().flatten()
    }

    fn grant_leading_readers(&mut self, to_wake: &mut WakeList) {
        let mut count = match self.holder {
            Holder::Free => 0,
            Holder::Readers(n) => n,
            Holder::Writer => return,
        };
        while let Some(front) = self.front() {
            if front.mode == LockMode::Read {
                if let Some(w) = self.pop_front() {
                    count += 1;
                    to_wake.push(w.tid);
                }
            } else {
                break;
            }
        }
        self.holder = if count == 0 {
            Holder::Free
        } else {
            Holder::Readers(count)
        };
    }

    fn grant_next_when_free(&mut self, to_wake: &mut WakeList) {
        if self.holder != Holder::Free {
            return;
        }
        if let Some(front) = self.front() {
            match front.mode {
                LockMode::Write => {
                    if let Some(w) = self.pop_front() {
                        self.holder = Holder::Writer;
                        to_wake.push(w.tid);
                    }
                }
                LockMode::Read => {
                    self.grant_leading_readers(to_wake);
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct WakeList {
    tids: [Option<ThreadId>; MAX_THREADS],
    len: usize,
    cursor: usize,
}

impl WakeList {
    fn push(&mut self, tid: ThreadId) {
        if let Some(slot) = self.tids.get_mut(self.len) {
            *slot = Some(tid);
            self.len += 1;
        }
    }

    fn current(self) -> Option<ThreadId> {
        self.tids.get(self.cursor).copied().flatten()
    }

    fn advance(&mut self) {
        self.cursor += 1;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Output {
    Load(Word),
    Store(Word, u32),
    Cas(Word, u32, u32),
    Add(Word, u32),
    Wait(Word, u32),
    Wake(Word, u32),
    Done,
    GaveUp,
}

impl fmt::Display for Output {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Load(w) => write!(f, "load {}", w.0),
            Self::Store(w, v) => write!(f, "store {} {v}", w.0),
            Self::Cas(w, old, new) => write!(f, "cas {} {old} {new}", w.0),
            Self::Add(w, d) => write!(f, "add {} {d}", w.0),
            Self::Wait(w, v) => write!(f, "wait {} {v}", w.0),
            Self::Wake(w, n) => write!(f, "wake {} {n}", w.0),
            Self::Done => f.write_str("done"),
            Self::GaveUp => f.write_str("gave_up"),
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
enum Request {
    Thread(ThreadId),
    LockRead,
    LockWrite,
    Unlock,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum WakeStep {
    NeedAdd,
    NeedWake,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum FinalAnswer {
    Done,
    GaveUp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Phase {
    Uninit,
    Idle {
        tid: ThreadId,
        held: Option<LockMode>,
    },
    LockLoadState {
        tid: ThreadId,
        mode: LockMode,
    },
    LockFastCas {
        tid: ThreadId,
        mode: LockMode,
        expected: u32,
    },
    LockLoadSeq {
        tid: ThreadId,
        mode: LockMode,
        observed: u32,
    },
    LockEnqueueCas {
        tid: ThreadId,
        mode: LockMode,
        expected: u32,
        seq: u32,
    },
    LockWaiting {
        tid: ThreadId,
        mode: LockMode,
    },
    LockRecheckSeq {
        tid: ThreadId,
        mode: LockMode,
    },
    LockRecheckState {
        tid: ThreadId,
        mode: LockMode,
        seq: u32,
    },
    CancelLoadState {
        tid: ThreadId,
        mode: LockMode,
    },
    CancelCas {
        tid: ThreadId,
        mode: LockMode,
        expected: u32,
        to_wake: WakeList,
    },
    UnlockLoadState {
        tid: ThreadId,
        held: LockMode,
    },
    UnlockCas {
        tid: ThreadId,
        held: LockMode,
        expected: u32,
        to_wake: WakeList,
    },
    Waking {
        tid: ThreadId,
        held: Option<LockMode>,
        to_wake: WakeList,
        step: WakeStep,
        finish: FinalAnswer,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Machine {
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
            phase: Phase::Uninit,
        }
    }

    pub fn answer(&mut self, line: &str) -> String {
        self.step(line).to_string()
    }

    pub fn step(&mut self, line: &str) -> Output {
        match self.phase {
            Phase::Uninit => {
                if let Some(Request::Thread(tid)) = parse_request(line) {
                    self.phase = Phase::Idle { tid, held: None };
                }
                Output::Done
            }
            Phase::Idle { tid, held } => match parse_request(line) {
                Some(Request::LockRead) => {
                    self.phase = Phase::LockLoadState {
                        tid,
                        mode: LockMode::Read,
                    };
                    Output::Load(Word::STATE)
                }
                Some(Request::LockWrite) => {
                    self.phase = Phase::LockLoadState {
                        tid,
                        mode: LockMode::Write,
                    };
                    Output::Load(Word::STATE)
                }
                Some(Request::Unlock) => {
                    let mode = held.unwrap_or(LockMode::Read);
                    self.phase = Phase::UnlockLoadState { tid, held: mode };
                    Output::Load(Word::STATE)
                }
                Some(Request::Thread(new_tid)) => {
                    self.phase = Phase::Idle {
                        tid: new_tid,
                        held: None,
                    };
                    Output::Done
                }
                None => Output::Done,
            },
            Phase::LockLoadState { tid, mode } => {
                let raw = parse_u32(line);
                self.try_acquire_or_enqueue(tid, mode, raw)
            }
            Phase::LockFastCas {
                tid,
                mode,
                expected,
            } => {
                let seen = parse_u32(line);
                if seen == expected {
                    self.phase = Phase::Idle {
                        tid,
                        held: Some(mode),
                    };
                    Output::Done
                } else {
                    self.try_acquire_or_enqueue(tid, mode, seen)
                }
            }
            Phase::LockLoadSeq {
                tid,
                mode,
                observed,
            } => {
                let seq = parse_u32(line);
                let mut state = LockState::decode(observed);
                state.push(Waiter { tid, mode });
                let next = state.encode();
                self.phase = Phase::LockEnqueueCas {
                    tid,
                    mode,
                    expected: observed,
                    seq,
                };
                Output::Cas(Word::STATE, observed, next)
            }
            Phase::LockEnqueueCas {
                tid,
                mode,
                expected,
                seq,
            } => {
                let seen = parse_u32(line);
                if seen == expected {
                    self.phase = Phase::LockWaiting { tid, mode };
                    Output::Wait(tid.as_word(), seq)
                } else {
                    self.try_acquire_or_enqueue(tid, mode, seen)
                }
            }
            Phase::LockWaiting { tid, mode } => match parse_wait_result(line) {
                WaitResult::Cancel => {
                    self.phase = Phase::CancelLoadState { tid, mode };
                    Output::Load(Word::STATE)
                }
                WaitResult::Stale | WaitResult::Woke => {
                    self.phase = Phase::LockRecheckSeq { tid, mode };
                    Output::Load(tid.as_word())
                }
            },
            Phase::LockRecheckSeq { tid, mode } => {
                let seq = parse_u32(line);
                self.phase = Phase::LockRecheckState { tid, mode, seq };
                Output::Load(Word::STATE)
            }
            Phase::LockRecheckState { tid, mode, seq } => {
                let raw = parse_u32(line);
                let state = LockState::decode(raw);
                if state.contains(tid) {
                    self.phase = Phase::LockWaiting { tid, mode };
                    Output::Wait(tid.as_word(), seq)
                } else {
                    self.phase = Phase::Idle {
                        tid,
                        held: Some(mode),
                    };
                    Output::Done
                }
            }
            Phase::CancelLoadState { tid, mode } => {
                let raw = parse_u32(line);
                self.try_cancel(tid, mode, raw)
            }
            Phase::CancelCas {
                tid,
                mode,
                expected,
                to_wake,
            } => {
                let seen = parse_u32(line);
                if seen == expected {
                    self.start_waking(tid, None, to_wake, FinalAnswer::GaveUp)
                } else {
                    self.try_cancel(tid, mode, seen)
                }
            }
            Phase::UnlockLoadState { tid, held } => {
                let raw = parse_u32(line);
                self.try_unlock(tid, held, raw)
            }
            Phase::UnlockCas {
                tid,
                held,
                expected,
                to_wake,
            } => {
                let seen = parse_u32(line);
                if seen == expected {
                    self.start_waking(tid, None, to_wake, FinalAnswer::Done)
                } else {
                    self.try_unlock(tid, held, seen)
                }
            }
            Phase::Waking {
                tid,
                held,
                mut to_wake,
                step,
                finish,
            } => match step {
                WakeStep::NeedAdd => {
                    if let Some(target) = to_wake.current() {
                        self.phase = Phase::Waking {
                            tid,
                            held,
                            to_wake,
                            step: WakeStep::NeedWake,
                            finish,
                        };
                        Output::Wake(target.as_word(), 1)
                    } else {
                        self.finish_waking(tid, held, finish)
                    }
                }
                WakeStep::NeedWake => {
                    to_wake.advance();
                    self.start_waking(tid, held, to_wake, finish)
                }
            },
        }
    }

    fn try_acquire_or_enqueue(&mut self, tid: ThreadId, mode: LockMode, raw: u32) -> Output {
        let mut state = LockState::decode(raw);
        let can_acquire = match mode {
            LockMode::Read => state.holder != Holder::Writer && state.len == 0,
            LockMode::Write => state.holder == Holder::Free && state.len == 0,
        };
        if can_acquire {
            state.holder = match (mode, state.holder) {
                (LockMode::Read, Holder::Free) => Holder::Readers(1),
                (LockMode::Read, Holder::Readers(n)) => Holder::Readers(n + 1),
                (LockMode::Write, _) | (LockMode::Read, Holder::Writer) => Holder::Writer,
            };
            let next = state.encode();
            self.phase = Phase::LockFastCas {
                tid,
                mode,
                expected: raw,
            };
            Output::Cas(Word::STATE, raw, next)
        } else {
            self.phase = Phase::LockLoadSeq {
                tid,
                mode,
                observed: raw,
            };
            Output::Load(tid.as_word())
        }
    }

    fn try_cancel(&mut self, tid: ThreadId, mode: LockMode, raw: u32) -> Output {
        let mut state = LockState::decode(raw);
        if !state.remove(tid) {
            self.phase = Phase::Idle {
                tid,
                held: Some(mode),
            };
            return Output::Done;
        }
        let mut to_wake = WakeList::default();
        if matches!(state.holder, Holder::Readers(_)) {
            state.grant_leading_readers(&mut to_wake);
        }
        let next = state.encode();
        self.phase = Phase::CancelCas {
            tid,
            mode,
            expected: raw,
            to_wake,
        };
        Output::Cas(Word::STATE, raw, next)
    }

    fn try_unlock(&mut self, tid: ThreadId, held: LockMode, raw: u32) -> Output {
        let mut state = LockState::decode(raw);
        state.holder = match (held, state.holder) {
            (LockMode::Write, _) | (LockMode::Read, Holder::Free | Holder::Readers(0 | 1)) => {
                Holder::Free
            }
            (LockMode::Read, Holder::Readers(n)) => Holder::Readers(n - 1),
            (LockMode::Read, Holder::Writer) => Holder::Writer,
        };
        let mut to_wake = WakeList::default();
        state.grant_next_when_free(&mut to_wake);
        let next = state.encode();
        self.phase = Phase::UnlockCas {
            tid,
            held,
            expected: raw,
            to_wake,
        };
        Output::Cas(Word::STATE, raw, next)
    }

    fn start_waking(
        &mut self,
        tid: ThreadId,
        held: Option<LockMode>,
        to_wake: WakeList,
        finish: FinalAnswer,
    ) -> Output {
        if let Some(target) = to_wake.current() {
            self.phase = Phase::Waking {
                tid,
                held,
                to_wake,
                step: WakeStep::NeedAdd,
                finish,
            };
            Output::Add(target.as_word(), 1)
        } else {
            self.finish_waking(tid, held, finish)
        }
    }

    fn finish_waking(
        &mut self,
        tid: ThreadId,
        held: Option<LockMode>,
        finish: FinalAnswer,
    ) -> Output {
        self.phase = Phase::Idle { tid, held };
        match finish {
            FinalAnswer::Done => Output::Done,
            FinalAnswer::GaveUp => Output::GaveUp,
        }
    }
}

fn parse_request(line: &str) -> Option<Request> {
    let mut parts = line.split_whitespace();
    match parts.next()? {
        "thread" => {
            let id = parts.next()?.parse::<u8>().ok()?;
            Some(Request::Thread(ThreadId::from_u8(id)?))
        }
        "lock_read" => Some(Request::LockRead),
        "lock_write" => Some(Request::LockWrite),
        "unlock" => Some(Request::Unlock),
        _ => None,
    }
}

fn parse_u32(line: &str) -> u32 {
    line.trim().parse::<u32>().unwrap_or(0)
}

fn parse_wait_result(line: &str) -> WaitResult {
    match line.trim() {
        "stale" => WaitResult::Stale,
        "cancel" => WaitResult::Cancel,
        _ => WaitResult::Woke,
    }
}
