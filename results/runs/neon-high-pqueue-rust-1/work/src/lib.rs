use std::collections::VecDeque;
use std::num::NonZeroU32;

const MEM_WORDS: u16 = 1024;
const MAX_THREADS: u8 = 4;
const MAX_TID: u8 = 7;
const MAX_SEQ: u16 = 511;
const MAX_VALUE: u32 = 1_000_000;
const VAL_MASK: u32 = 0x000F_FFFF;
const SEQ_SHIFT: u32 = 20;
const SEQ_MASK: u32 = 0x0000_01FF;
const TID_SHIFT: u32 = 29;
const TID_MASK: u32 = 0x0000_0007;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ThreadId(u8);

impl ThreadId {
    fn from_raw(raw: u8) -> Option<Self> {
        if raw <= MAX_TID {
            Some(Self(raw))
        } else {
            None
        }
    }

    fn parse(token: &str) -> Option<Self> {
        token.parse::<u8>().ok().and_then(Self::from_raw)
    }

    fn as_u32(self) -> u32 {
        u32::from(self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ThreadCount(u8);

impl ThreadCount {
    fn parse(token: &str) -> Option<Self> {
        let count = token.parse::<u8>().ok()?;
        if (1..=MAX_THREADS).contains(&count) {
            Some(Self(count))
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct WordIndex(u16);

impl WordIndex {
    const ZERO: Self = Self(0);

    fn new(index: u16) -> Option<Self> {
        if index < MEM_WORDS {
            Some(Self(index))
        } else {
            None
        }
    }

    fn next(self) -> Option<Self> {
        self.0.checked_add(1).and_then(Self::new)
    }

    fn prev(self) -> Option<Self> {
        self.0.checked_sub(1).map(Self)
    }

    fn as_u16(self) -> u16 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct QueueValue(NonZeroU32);

impl QueueValue {
    fn from_raw(raw: u32) -> Option<Self> {
        if raw <= MAX_VALUE {
            NonZeroU32::new(raw).map(Self)
        } else {
            None
        }
    }

    fn parse(token: &str) -> Option<Self> {
        token.parse::<u32>().ok().and_then(Self::from_raw)
    }

    fn get(self) -> u32 {
        self.0.get()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct SeqNum(u16);

impl SeqNum {
    fn from_raw(raw: u16) -> Option<Self> {
        if (1..=MAX_SEQ).contains(&raw) {
            Some(Self(raw))
        } else {
            None
        }
    }

    fn as_u32(self) -> u32 {
        u32::from(self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum OpKind {
    Put(QueueValue),
    Take,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum TakeResult {
    Empty,
    Value(QueueValue),
}

impl TakeResult {
    fn as_u32(self) -> u32 {
        match self {
            Self::Empty => 0,
            Self::Value(val) => val.get(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct LogEntry {
    tid: ThreadId,
    seq: SeqNum,
    kind: OpKind,
}

impl LogEntry {
    fn encode(self) -> u32 {
        let val = match self.kind {
            OpKind::Put(v) => v.get(),
            OpKind::Take => 0,
        };
        (self.tid.as_u32() << TID_SHIFT) | (self.seq.as_u32() << SEQ_SHIFT) | val
    }

    fn decode(raw: u32) -> Option<Self> {
        let tid_u8 = u8::try_from((raw >> TID_SHIFT) & TID_MASK).ok()?;
        let seq_u16 = u16::try_from((raw >> SEQ_SHIFT) & SEQ_MASK).ok()?;
        let val_u32 = raw & VAL_MASK;
        let tid = ThreadId::from_raw(tid_u8)?;
        let seq = SeqNum::from_raw(seq_u16)?;
        let kind = if val_u32 == 0 {
            OpKind::Take
        } else {
            OpKind::Put(QueueValue::from_raw(val_u32)?)
        };
        Some(Self { tid, seq, kind })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Request {
    Start { tid: ThreadId, count: ThreadCount },
    Put(QueueValue),
    Take,
}

impl Request {
    fn parse(line: &str) -> Option<Self> {
        let mut parts = line.split_ascii_whitespace();
        let cmd = parts.next()?;
        let req = match cmd {
            "start" => {
                let tid = ThreadId::parse(parts.next()?)?;
                let count = ThreadCount::parse(parts.next()?)?;
                Self::Start { tid, count }
            }
            "put" => {
                let val = QueueValue::parse(parts.next()?)?;
                Self::Put(val)
            }
            "take" => Self::Take,
            _ => return None,
        };
        if parts.next().is_some() {
            return None;
        }
        Some(req)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MemOp {
    Load(WordIndex),
    Cas { word: WordIndex, old: u32, new: u32 },
    Save(WordIndex),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Response {
    Ready { count: u16, last: TakeResult },
    DonePut,
    DoneTake(TakeResult),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Output {
    Mem(MemOp),
    Resp(Response),
}

impl Output {
    fn format(self) -> String {
        match self {
            Self::Mem(MemOp::Load(word)) => format!("load {}", word.as_u16()),
            Self::Mem(MemOp::Cas { word, old, new }) => {
                format!("cas {} {} {}", word.as_u16(), old, new)
            }
            Self::Mem(MemOp::Save(word)) => format!("save {}", word.as_u16()),
            Self::Resp(Response::Ready { count, last }) => {
                format!("ready {} {}", count, last.as_u32())
            }
            Self::Resp(Response::DonePut) => "done".to_owned(),
            Self::Resp(Response::DoneTake(val)) => format!("done {}", val.as_u32()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum StartPhase {
    ScanLoad { pos: WordIndex },
    SaveLast { len: u16 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum WorkPhase {
    ScanLoad { pos: WordIndex },
    SavePrev { pos: WordIndex },
    AttemptCas { pos: WordIndex },
    SaveSelf { pos: WordIndex, result: TakeResult },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Phase {
    Starting(StartPhase),
    Idle,
    Working { op: OpKind, phase: WorkPhase },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ActiveState {
    tid: ThreadId,
    local_len: u16,
    local_saved_len: u16,
    my_count: u16,
    my_last_result: TakeResult,
    queue: VecDeque<QueueValue>,
    phase: Phase,
}

impl ActiveState {
    fn new(tid: ThreadId) -> Self {
        Self {
            tid,
            local_len: 0,
            local_saved_len: 0,
            my_count: 0,
            my_last_result: TakeResult::Empty,
            queue: VecDeque::new(),
            phase: Phase::Starting(StartPhase::ScanLoad {
                pos: WordIndex::ZERO,
            }),
        }
    }

    fn apply_entry(&mut self, entry: LogEntry) {
        self.local_len = self.local_len.saturating_add(1);
        match entry.kind {
            OpKind::Put(val) => {
                self.queue.push_back(val);
                if entry.tid == self.tid {
                    self.my_count = self.my_count.saturating_add(1);
                    self.my_last_result = TakeResult::Empty;
                }
            }
            OpKind::Take => {
                let res = self
                    .queue
                    .pop_front()
                    .map_or(TakeResult::Empty, TakeResult::Value);
                if entry.tid == self.tid {
                    self.my_count = self.my_count.saturating_add(1);
                    self.my_last_result = res;
                }
            }
        }
    }

    fn next_entry(&self, op: OpKind) -> Option<LogEntry> {
        let seq = self.my_count.checked_add(1).and_then(SeqNum::from_raw)?;
        Some(LogEntry {
            tid: self.tid,
            seq,
            kind: op,
        })
    }

    fn step_starting(&mut self, phase: StartPhase, line: &str) -> Option<Output> {
        match phase {
            StartPhase::ScanLoad { pos } => {
                let raw = line.trim().parse::<u32>().ok()?;
                if raw == 0 {
                    let len = pos.as_u16();
                    if let Some(prev) = pos.prev() {
                        self.phase = Phase::Starting(StartPhase::SaveLast { len });
                        Some(Output::Mem(MemOp::Save(prev)))
                    } else {
                        self.phase = Phase::Idle;
                        Some(Output::Resp(Response::Ready {
                            count: self.my_count,
                            last: self.my_last_result,
                        }))
                    }
                } else {
                    let entry = LogEntry::decode(raw)?;
                    self.apply_entry(entry);
                    if let Some(next_pos) = pos.next() {
                        self.phase = Phase::Starting(StartPhase::ScanLoad { pos: next_pos });
                        Some(Output::Mem(MemOp::Load(next_pos)))
                    } else {
                        self.phase = Phase::Starting(StartPhase::SaveLast { len: MEM_WORDS });
                        Some(Output::Mem(MemOp::Save(pos)))
                    }
                }
            }
            StartPhase::SaveLast { len } => {
                if line.trim() != "ok" {
                    return None;
                }
                self.local_saved_len = len;
                self.phase = Phase::Idle;
                Some(Output::Resp(Response::Ready {
                    count: self.my_count,
                    last: self.my_last_result,
                }))
            }
        }
    }

    fn step_idle(&mut self, line: &str) -> Option<Output> {
        let req = Request::parse(line)?;
        let op = match req {
            Request::Put(val) => OpKind::Put(val),
            Request::Take => OpKind::Take,
            Request::Start { tid: _, count: _ } => return None,
        };
        let pos = WordIndex::new(self.local_len)?;
        self.phase = Phase::Working {
            op,
            phase: WorkPhase::ScanLoad { pos },
        };
        Some(Output::Mem(MemOp::Load(pos)))
    }

    fn step_working(&mut self, op: OpKind, phase: WorkPhase, line: &str) -> Option<Output> {
        match phase {
            WorkPhase::ScanLoad { pos } => {
                let raw = line.trim().parse::<u32>().ok()?;
                if raw == 0 {
                    if pos.as_u16() > self.local_saved_len {
                        let prev = pos.prev()?;
                        self.phase = Phase::Working {
                            op,
                            phase: WorkPhase::SavePrev { pos },
                        };
                        Some(Output::Mem(MemOp::Save(prev)))
                    } else {
                        let entry = self.next_entry(op)?;
                        self.phase = Phase::Working {
                            op,
                            phase: WorkPhase::AttemptCas { pos },
                        };
                        Some(Output::Mem(MemOp::Cas {
                            word: pos,
                            old: 0,
                            new: entry.encode(),
                        }))
                    }
                } else {
                    let entry = LogEntry::decode(raw)?;
                    self.apply_entry(entry);
                    let next_pos = pos.next()?;
                    self.phase = Phase::Working {
                        op,
                        phase: WorkPhase::ScanLoad { pos: next_pos },
                    };
                    Some(Output::Mem(MemOp::Load(next_pos)))
                }
            }
            WorkPhase::SavePrev { pos } => {
                if line.trim() != "ok" {
                    return None;
                }
                self.local_saved_len = pos.as_u16();
                let entry = self.next_entry(op)?;
                self.phase = Phase::Working {
                    op,
                    phase: WorkPhase::AttemptCas { pos },
                };
                Some(Output::Mem(MemOp::Cas {
                    word: pos,
                    old: 0,
                    new: entry.encode(),
                }))
            }
            WorkPhase::AttemptCas { pos } => {
                let seen = line.trim().parse::<u32>().ok()?;
                if seen == 0 {
                    let entry = self.next_entry(op)?;
                    self.apply_entry(entry);
                    let result = self.my_last_result;
                    self.phase = Phase::Working {
                        op,
                        phase: WorkPhase::SaveSelf { pos, result },
                    };
                    Some(Output::Mem(MemOp::Save(pos)))
                } else {
                    let entry = LogEntry::decode(seen)?;
                    self.apply_entry(entry);
                    let next_pos = pos.next()?;
                    self.phase = Phase::Working {
                        op,
                        phase: WorkPhase::ScanLoad { pos: next_pos },
                    };
                    Some(Output::Mem(MemOp::Load(next_pos)))
                }
            }
            WorkPhase::SaveSelf { pos, result } => {
                if line.trim() != "ok" {
                    return None;
                }
                self.local_saved_len = pos.as_u16().saturating_add(1);
                self.phase = Phase::Idle;
                match op {
                    OpKind::Put(_) => Some(Output::Resp(Response::DonePut)),
                    OpKind::Take => Some(Output::Resp(Response::DoneTake(result))),
                }
            }
        }
    }

    fn step(&mut self, line: &str) -> Option<Output> {
        match self.phase {
            Phase::Starting(start_phase) => self.step_starting(start_phase, line),
            Phase::Idle => self.step_idle(line),
            Phase::Working { op, phase } => self.step_working(op, phase, line),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
enum MachineState {
    #[default]
    Unstarted,
    Active(ActiveState),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Machine {
    state: MachineState,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        let output = match &mut self.state {
            MachineState::Unstarted => match Request::parse(line) {
                Some(Request::Start { tid, count: _ }) => {
                    self.state = MachineState::Active(ActiveState::new(tid));
                    Some(Output::Mem(MemOp::Load(WordIndex::ZERO)))
                }
                Some(Request::Put(_) | Request::Take) | None => None,
            },
            MachineState::Active(active) => active.step(line),
        };
        output.map_or_else(|| "error".to_owned(), Output::format)
    }
}
