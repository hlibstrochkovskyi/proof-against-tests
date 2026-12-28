use std::collections::VecDeque;

const MAX_THREADS: u8 = 4;
const MAX_OPS_PER_THREAD: u8 = 40;
const MAX_LOG_U8: u8 = MAX_THREADS * MAX_OPS_PER_THREAD;
const MAX_LOG: usize = 160;
const MAX_VALUE: u32 = 1_000_000;

const TAG_BIT: u32 = 1_u32 << 28;
const VAL_MASK: u32 = 0x000F_FFFF;
const SEQ_SHIFT: u32 = 20;
const SEQ_MASK: u32 = 0x3F;
const TID_SHIFT: u32 = 26;
const TID_MASK: u32 = 0x03;

const SAVED_LEN_ADDR: WordAddr = WordAddr(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct WordAddr(u16);

impl WordAddr {
    fn log(slot: u8) -> Self {
        Self(1 + u16::from(slot))
    }

    const fn get(self) -> u16 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ThreadId(u8);

impl ThreadId {
    const fn new(raw: u8) -> Option<Self> {
        if raw < MAX_THREADS {
            Some(Self(raw))
        } else {
            None
        }
    }

    const fn get(self) -> u8 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct OpSeq(u8);

impl OpSeq {
    const fn new(raw: u8) -> Option<Self> {
        if raw >= 1 && raw <= MAX_OPS_PER_THREAD {
            Some(Self(raw))
        } else {
            None
        }
    }

    const fn get(self) -> u8 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct QueueValue(u32);

impl QueueValue {
    const fn new(raw: u32) -> Option<Self> {
        if raw >= 1 && raw <= MAX_VALUE {
            Some(Self(raw))
        } else {
            None
        }
    }

    const fn get(self) -> u32 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum OpKind {
    Put(QueueValue),
    Take,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Entry {
    tid: ThreadId,
    seq: OpSeq,
    kind: OpKind,
}

impl Entry {
    const fn put(tid: ThreadId, seq: OpSeq, value: QueueValue) -> Self {
        Self {
            tid,
            seq,
            kind: OpKind::Put(value),
        }
    }

    const fn take(tid: ThreadId, seq: OpSeq) -> Self {
        Self {
            tid,
            seq,
            kind: OpKind::Take,
        }
    }

    fn encode(self) -> u32 {
        let val = match self.kind {
            OpKind::Put(v) => v.get(),
            OpKind::Take => 0,
        };
        TAG_BIT
            | (u32::from(self.tid.get()) << TID_SHIFT)
            | (u32::from(self.seq.get()) << SEQ_SHIFT)
            | val
    }

    fn decode(raw: u32) -> Option<Self> {
        if (raw & TAG_BIT) == 0 || (raw >> 29) != 0 {
            return None;
        }
        let tid_raw = u8::try_from((raw >> TID_SHIFT) & TID_MASK).ok()?;
        let seq_raw = u8::try_from((raw >> SEQ_SHIFT) & SEQ_MASK).ok()?;
        let val_raw = raw & VAL_MASK;
        let tid = ThreadId::new(tid_raw)?;
        let seq = OpSeq::new(seq_raw)?;
        let kind = if val_raw == 0 {
            OpKind::Take
        } else {
            OpKind::Put(QueueValue::new(val_raw)?)
        };
        Some(Self { tid, seq, kind })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Request {
    Start { tid: ThreadId },
    Put { value: QueueValue },
    Take,
}

impl Request {
    fn parse(line: &str) -> Option<Self> {
        let mut parts = line.split(' ');
        let cmd = parts.next()?;
        match cmd {
            "start" => {
                let tid_raw: u8 = parts.next()?.parse().ok()?;
                let _n: u8 = parts.next()?.parse().ok()?;
                if parts.next().is_some() {
                    return None;
                }
                Some(Self::Start {
                    tid: ThreadId::new(tid_raw)?,
                })
            }
            "put" => {
                let val_raw: u32 = parts.next()?.parse().ok()?;
                if parts.next().is_some() {
                    return None;
                }
                Some(Self::Put {
                    value: QueueValue::new(val_raw)?,
                })
            }
            "take" => {
                if parts.next().is_some() {
                    return None;
                }
                Some(Self::Take)
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum MemOp {
    Load(WordAddr),
    Cas { addr: WordAddr, old: u32, new: u32 },
    Save(WordAddr),
}

impl MemOp {
    fn format(self) -> String {
        match self {
            Self::Load(addr) => format!("load {}", addr.get()),
            Self::Cas { addr, old, new } => format!("cas {} {old} {new}", addr.get()),
            Self::Save(addr) => format!("save {}", addr.get()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Reply {
    Mem(MemOp),
    Ready { count: u8, last: u32 },
    DonePut,
    DoneTake { value: u32 },
}

impl Reply {
    fn format(self) -> String {
        match self {
            Self::Mem(op) => op.format(),
            Self::Ready { count, last } => format!("ready {count} {last}"),
            Self::DonePut => "done".to_owned(),
            Self::DoneTake { value } => format!("done {value}"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum State {
    #[default]
    Idle,
    StartLoadSavedLen,
    StartScanLoad {
        slot: u8,
    },
    StartScanSave {
        slot: u8,
    },
    StartScanCasSaved {
        slot: u8,
    },
    StartSaveSavedLen {
        saved_end: u8,
    },
    StartFillMissing {
        next_idx: u8,
        end: u8,
    },
    OpLoadSavedLen {
        entry: Entry,
    },
    OpLoadSlot {
        entry: Entry,
        slot: u8,
    },
    OpCasSlot {
        entry: Entry,
        slot: u8,
    },
    OpSaveOccupied {
        entry: Entry,
        slot: u8,
    },
    OpCasSavedOccupied {
        entry: Entry,
        slot: u8,
    },
    OpSaveSavedOccupied {
        entry: Entry,
        next_slot: u8,
    },
    OpSaveWon {
        entry: Entry,
        slot: u8,
    },
    OpCasSavedWon {
        entry: Entry,
        slot: u8,
    },
    OpSaveSavedWon {
        entry: Entry,
        slot: u8,
    },
    TakeFillMissing {
        slot: u8,
        next_idx: u8,
    },
}

fn clamp_slot(raw: u32) -> u8 {
    u8::try_from(raw).unwrap_or(MAX_LOG_U8).min(MAX_LOG_U8)
}

fn parse_u32(line: &str) -> u32 {
    line.trim().parse().unwrap_or(0)
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Machine {
    tid: Option<ThreadId>,
    last_k: u8,
    known_saved: u8,
    state: State,
    log: [Option<Entry>; MAX_LOG],
}

impl Default for Machine {
    fn default() -> Self {
        Self::new()
    }
}

impl Machine {
    pub const fn new() -> Self {
        Self {
            tid: None,
            last_k: 0,
            known_saved: 0,
            state: State::Idle,
            log: [None; MAX_LOG],
        }
    }

    pub fn answer(&mut self, line: &str) -> String {
        self.step(line).format()
    }

    fn set_log(&mut self, slot: u8, entry: Option<Entry>) {
        if let Some(cell) = self.log.get_mut(usize::from(slot)) {
            *cell = entry;
        }
    }

    fn next_missing(&self, start: u8, end: u8) -> Option<u8> {
        let mut idx = start;
        while idx < end {
            if matches!(self.log.get(usize::from(idx)), Some(None)) {
                return Some(idx);
            }
            idx = idx.saturating_add(1);
        }
        None
    }

    fn replay_for_start(&self, end: u8) -> (u8, u32) {
        let Some(my_tid) = self.tid else {
            return (0, 0);
        };
        let mut queue = VecDeque::new();
        let mut last_seq = 0_u8;
        let mut last_result = 0_u32;
        for entry in self.log.iter().take(usize::from(end)).flatten() {
            let result = match entry.kind {
                OpKind::Put(val) => {
                    queue.push_back(val.get());
                    0
                }
                OpKind::Take => queue.pop_front().unwrap_or(0),
            };
            if entry.tid == my_tid && entry.seq.get() >= last_seq {
                last_seq = entry.seq.get();
                last_result = result;
            }
        }
        (last_seq, last_result)
    }

    fn replay_for_take(&self, slot: u8) -> u32 {
        let mut queue = VecDeque::new();
        let mut last_result = 0_u32;
        for entry in self
            .log
            .iter()
            .take(usize::from(slot).saturating_add(1))
            .flatten()
        {
            last_result = match entry.kind {
                OpKind::Put(val) => {
                    queue.push_back(val.get());
                    0
                }
                OpKind::Take => queue.pop_front().unwrap_or(0),
            };
        }
        last_result
    }

    fn finish_start(&mut self, saved_end: u8) -> Reply {
        let (count, last) = self.replay_for_start(saved_end);
        self.last_k = count;
        self.state = State::Idle;
        Reply::Ready { count, last }
    }

    fn finish_op_done(entry: Entry) -> Reply {
        match entry.kind {
            OpKind::Put(_) => Reply::DonePut,
            OpKind::Take => Reply::DoneTake { value: 0 },
        }
    }

    fn start_or_finish_fill(&mut self, saved_end: u8) -> Reply {
        if let Some(next_idx) = self.next_missing(0, saved_end) {
            self.state = State::StartFillMissing {
                next_idx,
                end: saved_end,
            };
            Reply::Mem(MemOp::Load(WordAddr::log(next_idx)))
        } else {
            self.finish_start(saved_end)
        }
    }

    fn handle_idle(&mut self, line: &str) -> Reply {
        let Some(request) = Request::parse(line) else {
            return Reply::Ready { count: 0, last: 0 };
        };
        match request {
            Request::Start { tid } => {
                self.tid = Some(tid);
                self.last_k = 0;
                self.known_saved = 0;
                self.log = [None; MAX_LOG];
                self.state = State::StartLoadSavedLen;
                Reply::Mem(MemOp::Load(SAVED_LEN_ADDR))
            }
            Request::Put { value } => {
                let (Some(tid), Some(seq)) = (self.tid, OpSeq::new(self.last_k.saturating_add(1)))
                else {
                    return Reply::DonePut;
                };
                let entry = Entry::put(tid, seq, value);
                self.state = State::OpLoadSavedLen { entry };
                Reply::Mem(MemOp::Load(SAVED_LEN_ADDR))
            }
            Request::Take => {
                let (Some(tid), Some(seq)) = (self.tid, OpSeq::new(self.last_k.saturating_add(1)))
                else {
                    return Reply::DoneTake { value: 0 };
                };
                let entry = Entry::take(tid, seq);
                self.state = State::OpLoadSavedLen { entry };
                Reply::Mem(MemOp::Load(SAVED_LEN_ADDR))
            }
        }
    }

    fn step(&mut self, line: &str) -> Reply {
        match self.state {
            State::Idle => self.handle_idle(line),
            State::StartLoadSavedLen => {
                let saved_end = clamp_slot(parse_u32(line));
                if saved_end < MAX_LOG_U8 {
                    self.state = State::StartScanLoad { slot: saved_end };
                    Reply::Mem(MemOp::Load(WordAddr::log(saved_end)))
                } else {
                    self.state = State::StartSaveSavedLen { saved_end };
                    Reply::Mem(MemOp::Save(SAVED_LEN_ADDR))
                }
            }
            State::StartScanLoad { slot } => {
                let raw = parse_u32(line);
                if raw == 0 {
                    self.state = State::StartSaveSavedLen { saved_end: slot };
                    Reply::Mem(MemOp::Save(SAVED_LEN_ADDR))
                } else {
                    self.set_log(slot, Entry::decode(raw));
                    self.state = State::StartScanSave { slot };
                    Reply::Mem(MemOp::Save(WordAddr::log(slot)))
                }
            }
            State::StartScanSave { slot } => {
                let next = slot.saturating_add(1);
                self.state = State::StartScanCasSaved { slot };
                Reply::Mem(MemOp::Cas {
                    addr: SAVED_LEN_ADDR,
                    old: u32::from(slot),
                    new: u32::from(next),
                })
            }
            State::StartScanCasSaved { slot } => {
                let seen = clamp_slot(parse_u32(line));
                let next_slot = seen.max(slot.saturating_add(1));
                if next_slot < MAX_LOG_U8 {
                    self.state = State::StartScanLoad { slot: next_slot };
                    Reply::Mem(MemOp::Load(WordAddr::log(next_slot)))
                } else {
                    self.state = State::StartSaveSavedLen {
                        saved_end: next_slot,
                    };
                    Reply::Mem(MemOp::Save(SAVED_LEN_ADDR))
                }
            }
            State::StartSaveSavedLen { saved_end } => {
                self.known_saved = saved_end;
                self.start_or_finish_fill(saved_end)
            }
            State::StartFillMissing { next_idx, end } => {
                self.set_log(next_idx, Entry::decode(parse_u32(line)));
                if let Some(idx) = self.next_missing(next_idx.saturating_add(1), end) {
                    self.state = State::StartFillMissing { next_idx: idx, end };
                    Reply::Mem(MemOp::Load(WordAddr::log(idx)))
                } else {
                    self.finish_start(end)
                }
            }
            State::OpLoadSavedLen { entry } => {
                let slot = clamp_slot(parse_u32(line)).max(self.known_saved);
                if slot < MAX_LOG_U8 {
                    self.state = State::OpLoadSlot { entry, slot };
                    Reply::Mem(MemOp::Load(WordAddr::log(slot)))
                } else {
                    self.state = State::Idle;
                    Self::finish_op_done(entry)
                }
            }
            State::OpLoadSlot { entry, slot } => {
                let raw = parse_u32(line);
                if raw == 0 {
                    self.state = State::OpCasSlot { entry, slot };
                    Reply::Mem(MemOp::Cas {
                        addr: WordAddr::log(slot),
                        old: 0,
                        new: entry.encode(),
                    })
                } else {
                    self.set_log(slot, Entry::decode(raw));
                    self.state = State::OpSaveOccupied { entry, slot };
                    Reply::Mem(MemOp::Save(WordAddr::log(slot)))
                }
            }
            State::OpCasSlot { entry, slot } => {
                let seen = parse_u32(line);
                if seen == 0 {
                    self.set_log(slot, Some(entry));
                    self.state = State::OpSaveWon { entry, slot };
                    Reply::Mem(MemOp::Save(WordAddr::log(slot)))
                } else {
                    self.set_log(slot, Entry::decode(seen));
                    self.state = State::OpSaveOccupied { entry, slot };
                    Reply::Mem(MemOp::Save(WordAddr::log(slot)))
                }
            }
            State::OpSaveOccupied { entry, slot } => {
                let next = slot.saturating_add(1);
                self.state = State::OpCasSavedOccupied { entry, slot };
                Reply::Mem(MemOp::Cas {
                    addr: SAVED_LEN_ADDR,
                    old: u32::from(slot),
                    new: u32::from(next),
                })
            }
            State::OpCasSavedOccupied { entry, slot } => {
                let seen = clamp_slot(parse_u32(line));
                let next_slot = seen.max(slot.saturating_add(1));
                self.state = State::OpSaveSavedOccupied { entry, next_slot };
                Reply::Mem(MemOp::Save(SAVED_LEN_ADDR))
            }
            State::OpSaveSavedOccupied { entry, next_slot } => {
                self.known_saved = next_slot;
                if next_slot < MAX_LOG_U8 {
                    self.state = State::OpLoadSlot {
                        entry,
                        slot: next_slot,
                    };
                    Reply::Mem(MemOp::Load(WordAddr::log(next_slot)))
                } else {
                    self.state = State::Idle;
                    Self::finish_op_done(entry)
                }
            }
            State::OpSaveWon { entry, slot } => {
                let next = slot.saturating_add(1);
                self.state = State::OpCasSavedWon { entry, slot };
                Reply::Mem(MemOp::Cas {
                    addr: SAVED_LEN_ADDR,
                    old: u32::from(slot),
                    new: u32::from(next),
                })
            }
            State::OpCasSavedWon { entry, slot } => {
                let seen = clamp_slot(parse_u32(line));
                self.known_saved = seen.max(slot.saturating_add(1));
                self.state = State::OpSaveSavedWon { entry, slot };
                Reply::Mem(MemOp::Save(SAVED_LEN_ADDR))
            }
            State::OpSaveSavedWon { entry, slot } => {
                self.last_k = entry.seq.get();
                match entry.kind {
                    OpKind::Put(_) => {
                        self.state = State::Idle;
                        Reply::DonePut
                    }
                    OpKind::Take => {
                        if let Some(next_idx) = self.next_missing(0, slot) {
                            self.state = State::TakeFillMissing { slot, next_idx };
                            Reply::Mem(MemOp::Load(WordAddr::log(next_idx)))
                        } else {
                            let value = self.replay_for_take(slot);
                            self.state = State::Idle;
                            Reply::DoneTake { value }
                        }
                    }
                }
            }
            State::TakeFillMissing { slot, next_idx } => {
                self.set_log(next_idx, Entry::decode(parse_u32(line)));
                if let Some(idx) = self.next_missing(next_idx.saturating_add(1), slot) {
                    self.state = State::TakeFillMissing {
                        slot,
                        next_idx: idx,
                    };
                    Reply::Mem(MemOp::Load(WordAddr::log(idx)))
                } else {
                    let value = self.replay_for_take(slot);
                    self.state = State::Idle;
                    Reply::DoneTake { value }
                }
            }
        }
    }
}
