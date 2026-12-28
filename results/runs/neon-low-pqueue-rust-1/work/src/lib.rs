use std::collections::VecDeque;
use std::num::NonZeroU32;

const TAIL_WORD: u16 = 1023;
const MAX_THREADS: u8 = 4;
const MAX_SEQ: u8 = 40;
const MAX_VALUE: u32 = 1_000_000;
const VAL_MASK: u32 = (1 << 20) - 1;
const SEQ_SHIFT: u32 = 20;
const SEQ_MASK: u32 = (1 << 6) - 1;
const TID_SHIFT: u32 = 26;
const TID_MASK: u32 = (1 << 4) - 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ThreadId(u8);

impl ThreadId {
    fn new(raw: u8) -> Option<Self> {
        if raw < MAX_THREADS {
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
struct Seq(u8);

impl Seq {
    fn new(raw: u8) -> Option<Self> {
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
enum Op {
    Put(NonZeroU32),
    Take,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct LogEntry {
    tid: ThreadId,
    seq: Seq,
    op: Op,
}

impl LogEntry {
    fn encode(self) -> u32 {
        let val = match self.op {
            Op::Put(v) => v.get(),
            Op::Take => 0,
        };
        val | (self.seq.as_u32() << SEQ_SHIFT) | (self.tid.as_u32() << TID_SHIFT)
    }

    fn decode(raw: u32) -> Option<Self> {
        if raw == 0 {
            return None;
        }
        let val = raw & VAL_MASK;
        let seq_raw = u8::try_from((raw >> SEQ_SHIFT) & SEQ_MASK).ok()?;
        let tid_raw = u8::try_from((raw >> TID_SHIFT) & TID_MASK).ok()?;
        let seq = Seq::new(seq_raw)?;
        let tid = ThreadId::new(tid_raw)?;
        let op = if val == 0 {
            Op::Take
        } else if val <= MAX_VALUE {
            Op::Put(NonZeroU32::new(val)?)
        } else {
            return None;
        };
        Some(Self { tid, seq, op })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Request {
    Start { tid: ThreadId },
    Put(NonZeroU32),
    Take,
}

fn parse_request(line: &str) -> Option<Request> {
    let mut parts = line.split(' ');
    match parts.next()? {
        "start" => {
            let tid_raw: u8 = parts.next()?.parse().ok()?;
            let _n: u8 = parts.next()?.parse().ok()?;
            if parts.next().is_some() {
                return None;
            }
            Some(Request::Start {
                tid: ThreadId::new(tid_raw)?,
            })
        }
        "put" => {
            let val_raw: u32 = parts.next()?.parse().ok()?;
            if parts.next().is_some() || val_raw == 0 || val_raw > MAX_VALUE {
                return None;
            }
            Some(Request::Put(NonZeroU32::new(val_raw)?))
        }
        "take" => {
            if parts.next().is_some() {
                return None;
            }
            Some(Request::Take)
        }
        _ => None,
    }
}

fn parse_u32(line: &str) -> u32 {
    line.parse().unwrap_or(0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum StartStep {
    LoadTail,
    LoadSlot { pos: u16, tail: u16 },
    SaveSlot { pos: u16, tail: u16 },
    AdvanceTail { pos: u16 },
    SaveTail,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct StartState {
    tid: ThreadId,
    count: u8,
    last_result: u32,
    step: StartStep,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum OpStep {
    LoadTail,
    LoadSlot { pos: u16 },
    SaveHelpSlot { pos: u16 },
    AdvanceHelpTail { pos: u16 },
    CasSlot { pos: u16 },
    SaveOwnSlot { pos: u16 },
    AdvanceOwnTail { pos: u16 },
    SaveTail { my_pos: u16 },
    CatchUp { my_pos: u16, read_pos: u16 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct OpState {
    tid: ThreadId,
    next_seq: u8,
    entry: LogEntry,
    step: OpStep,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    Unstarted,
    Idle { tid: ThreadId, next_seq: u8 },
    Starting(StartState),
    Running(OpState),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Machine {
    state: State,
    log_len: u16,
    queue: VecDeque<NonZeroU32>,
}

impl Default for Machine {
    fn default() -> Self {
        Self::new()
    }
}

impl Machine {
    pub fn new() -> Self {
        Self {
            state: State::Unstarted,
            log_len: 0,
            queue: VecDeque::new(),
        }
    }

    fn apply_entry(&mut self, entry: LogEntry) -> u32 {
        self.log_len = self.log_len.saturating_add(1);
        match entry.op {
            Op::Put(v) => {
                self.queue.push_back(v);
                0
            }
            Op::Take => self.queue.pop_front().map_or(0, NonZeroU32::get),
        }
    }

    pub fn answer(&mut self, line: &str) -> String {
        match self.state {
            State::Unstarted => self.handle_unstarted(line),
            State::Idle { tid, next_seq } => self.handle_idle(tid, next_seq, line),
            State::Starting(start) => self.handle_start(start, line),
            State::Running(op) => self.handle_op(op, line),
        }
    }

    fn handle_unstarted(&mut self, line: &str) -> String {
        let Some(Request::Start { tid }) = parse_request(line) else {
            return String::from("ready 0 0");
        };
        self.state = State::Starting(StartState {
            tid,
            count: 0,
            last_result: 0,
            step: StartStep::LoadTail,
        });
        format!("load {TAIL_WORD}")
    }

    fn handle_idle(&mut self, tid: ThreadId, next_seq: u8, line: &str) -> String {
        let Some(req) = parse_request(line) else {
            return String::from("done");
        };
        let op = match req {
            Request::Put(v) => Op::Put(v),
            Request::Take => Op::Take,
            Request::Start { tid: new_tid } => {
                self.log_len = 0;
                self.queue.clear();
                self.state = State::Starting(StartState {
                    tid: new_tid,
                    count: 0,
                    last_result: 0,
                    step: StartStep::LoadTail,
                });
                return format!("load {TAIL_WORD}");
            }
        };
        let Some(seq) = Seq::new(next_seq) else {
            return match op {
                Op::Put(_) => String::from("done"),
                Op::Take => String::from("done 0"),
            };
        };
        let entry = LogEntry { tid, seq, op };
        self.state = State::Running(OpState {
            tid,
            next_seq,
            entry,
            step: OpStep::LoadTail,
        });
        format!("load {TAIL_WORD}")
    }

    fn handle_start(&mut self, mut start: StartState, line: &str) -> String {
        match start.step {
            StartStep::LoadTail => {
                let tail = u16::try_from(parse_u32(line)).unwrap_or(TAIL_WORD);
                start.step = StartStep::LoadSlot { pos: 0, tail };
                self.state = State::Starting(start);
                String::from("load 0")
            }
            StartStep::LoadSlot { pos, tail } => {
                let raw = parse_u32(line);
                if let Some(entry) = LogEntry::decode(raw) {
                    let res = self.apply_entry(entry);
                    if entry.tid == start.tid {
                        start.count = start.count.saturating_add(1);
                        start.last_result = res;
                    }
                    if pos < tail {
                        let next_pos = pos.saturating_add(1);
                        start.step = StartStep::LoadSlot {
                            pos: next_pos,
                            tail,
                        };
                        self.state = State::Starting(start);
                        format!("load {next_pos}")
                    } else {
                        start.step = StartStep::SaveSlot { pos, tail };
                        self.state = State::Starting(start);
                        format!("save {pos}")
                    }
                } else {
                    start.step = StartStep::SaveTail;
                    self.state = State::Starting(start);
                    format!("save {TAIL_WORD}")
                }
            }
            StartStep::SaveSlot { pos, tail: _ } => {
                let next_pos = pos.saturating_add(1);
                start.step = StartStep::AdvanceTail { pos };
                self.state = State::Starting(start);
                format!("cas {TAIL_WORD} {pos} {next_pos}")
            }
            StartStep::AdvanceTail { pos } => {
                let seen = u16::try_from(parse_u32(line)).unwrap_or(TAIL_WORD);
                let next_pos = pos.saturating_add(1);
                let new_tail = seen.max(next_pos);
                start.step = StartStep::LoadSlot {
                    pos: next_pos,
                    tail: new_tail,
                };
                self.state = State::Starting(start);
                format!("load {next_pos}")
            }
            StartStep::SaveTail => {
                self.state = State::Idle {
                    tid: start.tid,
                    next_seq: start.count.saturating_add(1),
                };
                format!("ready {} {}", start.count, start.last_result)
            }
        }
    }

    fn handle_op(&mut self, mut op: OpState, line: &str) -> String {
        match op.step {
            OpStep::LoadTail => {
                let tail = u16::try_from(parse_u32(line)).unwrap_or(TAIL_WORD);
                op.step = OpStep::LoadSlot { pos: tail };
                self.state = State::Running(op);
                format!("load {tail}")
            }
            OpStep::LoadSlot { pos } => {
                let raw = parse_u32(line);
                if raw == 0 {
                    op.step = OpStep::CasSlot { pos };
                    self.state = State::Running(op);
                    format!("cas {pos} 0 {}", op.entry.encode())
                } else {
                    op.step = OpStep::SaveHelpSlot { pos };
                    self.state = State::Running(op);
                    format!("save {pos}")
                }
            }
            OpStep::SaveHelpSlot { pos } => {
                let next_pos = pos.saturating_add(1);
                op.step = OpStep::AdvanceHelpTail { pos };
                self.state = State::Running(op);
                format!("cas {TAIL_WORD} {pos} {next_pos}")
            }
            OpStep::AdvanceHelpTail { pos } => {
                let seen = u16::try_from(parse_u32(line)).unwrap_or(TAIL_WORD);
                let next_pos = seen.max(pos.saturating_add(1));
                op.step = OpStep::LoadSlot { pos: next_pos };
                self.state = State::Running(op);
                format!("load {next_pos}")
            }
            OpStep::CasSlot { pos } => {
                let seen = parse_u32(line);
                if seen == 0 {
                    op.step = OpStep::SaveOwnSlot { pos };
                    self.state = State::Running(op);
                    format!("save {pos}")
                } else {
                    op.step = OpStep::SaveHelpSlot { pos };
                    self.state = State::Running(op);
                    format!("save {pos}")
                }
            }
            OpStep::SaveOwnSlot { pos } => {
                let next_pos = pos.saturating_add(1);
                op.step = OpStep::AdvanceOwnTail { pos };
                self.state = State::Running(op);
                format!("cas {TAIL_WORD} {pos} {next_pos}")
            }
            OpStep::AdvanceOwnTail { pos } => {
                op.step = OpStep::SaveTail { my_pos: pos };
                self.state = State::Running(op);
                format!("save {TAIL_WORD}")
            }
            OpStep::SaveTail { my_pos } => match op.entry.op {
                Op::Put(_) => {
                    self.state = State::Idle {
                        tid: op.tid,
                        next_seq: op.next_seq.saturating_add(1),
                    };
                    String::from("done")
                }
                Op::Take => {
                    if self.log_len < my_pos {
                        let read_pos = self.log_len;
                        op.step = OpStep::CatchUp { my_pos, read_pos };
                        self.state = State::Running(op);
                        format!("load {read_pos}")
                    } else {
                        let res = self.apply_entry(op.entry);
                        self.state = State::Idle {
                            tid: op.tid,
                            next_seq: op.next_seq.saturating_add(1),
                        };
                        format!("done {res}")
                    }
                }
            },
            OpStep::CatchUp { my_pos, read_pos } => {
                let raw = parse_u32(line);
                if let Some(entry) = LogEntry::decode(raw) {
                    let _ = self.apply_entry(entry);
                }
                let next_read = read_pos.saturating_add(1);
                if next_read < my_pos {
                    op.step = OpStep::CatchUp {
                        my_pos,
                        read_pos: next_read,
                    };
                    self.state = State::Running(op);
                    format!("load {next_read}")
                } else {
                    let res = self.apply_entry(op.entry);
                    self.state = State::Idle {
                        tid: op.tid,
                        next_seq: op.next_seq.saturating_add(1),
                    };
                    format!("done {res}")
                }
            }
        }
    }
}
