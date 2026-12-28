use std::collections::VecDeque;

pub const MAX_LOG_LEN: usize = 160;
const PRESENT_BIT: u32 = 1 << 28;
const VAL_MASK: u32 = (1 << 20) - 1;
const OP_NUM_SHIFT: u32 = 20;
const OP_NUM_MASK: u32 = (1 << 6) - 1;
const TID_SHIFT: u32 = 26;
const TID_MASK: u32 = (1 << 2) - 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ThreadId(u8);

impl ThreadId {
    fn from_u32(raw: u32) -> Option<Self> {
        if raw < 4 {
            u8::try_from(raw).ok().map(Self)
        } else {
            None
        }
    }

    fn as_u32(self) -> u32 {
        u32::from(self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct OpNum(u8);

impl OpNum {
    fn new(raw: u8) -> Option<Self> {
        if (1..=40).contains(&raw) {
            Some(Self(raw))
        } else {
            None
        }
    }

    fn as_u32(self) -> u32 {
        u32::from(self.0)
    }

    fn next(self) -> Option<Self> {
        Self::new(self.0.saturating_add(1))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum OpKind {
    Put(u32),
    Take,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Entry {
    tid: ThreadId,
    op_num: OpNum,
    kind: OpKind,
}

impl Entry {
    fn encode(self) -> u32 {
        let val = match self.kind {
            OpKind::Put(v) => v & VAL_MASK,
            OpKind::Take => 0,
        };
        PRESENT_BIT
            | (self.tid.as_u32() << TID_SHIFT)
            | (self.op_num.as_u32() << OP_NUM_SHIFT)
            | val
    }

    fn decode(word: u32) -> Option<Self> {
        if (word & PRESENT_BIT) == 0 {
            return None;
        }
        let tid_raw = (word >> TID_SHIFT) & TID_MASK;
        let op_num_raw = (word >> OP_NUM_SHIFT) & OP_NUM_MASK;
        let val = word & VAL_MASK;
        let tid = ThreadId::from_u32(tid_raw)?;
        let op_num = OpNum::new(u8::try_from(op_num_raw).ok()?)?;
        let kind = if val == 0 {
            OpKind::Take
        } else {
            OpKind::Put(val)
        };
        Some(Self { tid, op_num, kind })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Request {
    Start { tid: ThreadId },
    Put { val: u32 },
    Take,
}

fn parse_request(line: &str) -> Option<Request> {
    let mut parts = line.split_whitespace();
    let cmd = parts.next()?;
    match cmd {
        "start" => {
            let tid_val = parts.next()?.parse::<u32>().ok()?;
            let _n = parts.next()?.parse::<u32>().ok()?;
            let tid = ThreadId::from_u32(tid_val)?;
            Some(Request::Start { tid })
        }
        "put" => {
            let val = parts.next()?.parse::<u32>().ok()?;
            Some(Request::Put { val })
        }
        "take" => Some(Request::Take),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Phase {
    StartScan { tid: ThreadId, slot: usize },
    StartSave { tid: ThreadId, last_slot: usize },
    OpScan { entry: Entry, slot: usize },
    OpSavePrev { entry: Entry, slot: usize },
    OpCas { entry: Entry, slot: usize },
    OpSaveSelf { entry: Entry, slot: usize },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Machine {
    tid: Option<ThreadId>,
    next_op: Option<OpNum>,
    log: Vec<Entry>,
    phase: Option<Phase>,
    skip_save_prev: bool,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn new_without_save_prev() -> Self {
        Self {
            skip_save_prev: true,
            ..Self::default()
        }
    }

    pub fn answer(&mut self, line: &str) -> String {
        if let Some(phase) = self.phase.take() {
            return self.step(phase, line);
        }

        let Some(req) = parse_request(line) else {
            return "done".to_owned();
        };

        match req {
            Request::Start { tid } => {
                self.tid = Some(tid);
                self.log.clear();
                self.phase = Some(Phase::StartScan { tid, slot: 0 });
                "load 0".to_owned()
            }
            Request::Put { val } => self.begin_op(OpKind::Put(val)),
            Request::Take => self.begin_op(OpKind::Take),
        }
    }

    fn begin_op(&mut self, kind: OpKind) -> String {
        let Some(tid) = self.tid else {
            return "done".to_owned();
        };
        let Some(op_num) = self.next_op else {
            return "done".to_owned();
        };
        let entry = Entry { tid, op_num, kind };
        let slot = self.log.len();
        if slot >= MAX_LOG_LEN {
            return match kind {
                OpKind::Put(_) => "done".to_owned(),
                OpKind::Take => "done 0".to_owned(),
            };
        }
        self.phase = Some(Phase::OpScan { entry, slot });
        format!("load {slot}")
    }

    fn step(&mut self, phase: Phase, reply: &str) -> String {
        match phase {
            Phase::StartScan { tid, slot } => {
                let word = reply.trim().parse::<u32>().unwrap_or(0);
                if let Some(entry) = Entry::decode(word) {
                    self.log.push(entry);
                    let next_slot = slot.saturating_add(1);
                    if next_slot < MAX_LOG_LEN {
                        self.phase = Some(Phase::StartScan {
                            tid,
                            slot: next_slot,
                        });
                        format!("load {next_slot}")
                    } else {
                        self.phase = Some(Phase::StartSave {
                            tid,
                            last_slot: slot,
                        });
                        format!("save {slot}")
                    }
                } else if let Some(last_slot) = slot.checked_sub(1) {
                    self.phase = Some(Phase::StartSave { tid, last_slot });
                    format!("save {last_slot}")
                } else {
                    let (k, r) = self.replay_for(tid);
                    self.next_op = OpNum::new(k.saturating_add(1));
                    format!("ready {k} {r}")
                }
            }
            Phase::StartSave { tid, last_slot: _ } => {
                let (k, r) = self.replay_for(tid);
                self.next_op = OpNum::new(k.saturating_add(1));
                format!("ready {k} {r}")
            }
            Phase::OpScan { entry, slot } => {
                let word = reply.trim().parse::<u32>().unwrap_or(0);
                if let Some(existing) = Entry::decode(word) {
                    self.log.push(existing);
                    let next_slot = slot.saturating_add(1);
                    if next_slot < MAX_LOG_LEN {
                        self.phase = Some(Phase::OpScan {
                            entry,
                            slot: next_slot,
                        });
                        format!("load {next_slot}")
                    } else {
                        self.finish_op(entry)
                    }
                } else if slot > 0 && !self.skip_save_prev {
                    let prev = slot.saturating_sub(1);
                    self.phase = Some(Phase::OpSavePrev { entry, slot });
                    format!("save {prev}")
                } else {
                    let encoded = entry.encode();
                    self.phase = Some(Phase::OpCas { entry, slot });
                    format!("cas {slot} 0 {encoded}")
                }
            }
            Phase::OpSavePrev { entry, slot } => {
                let encoded = entry.encode();
                self.phase = Some(Phase::OpCas { entry, slot });
                format!("cas {slot} 0 {encoded}")
            }
            Phase::OpCas { entry, slot } => {
                let seen = reply.trim().parse::<u32>().unwrap_or(0);
                if seen == 0 {
                    self.log.push(entry);
                    self.phase = Some(Phase::OpSaveSelf { entry, slot });
                    format!("save {slot}")
                } else if let Some(existing) = Entry::decode(seen) {
                    self.log.push(existing);
                    let next_slot = slot.saturating_add(1);
                    if next_slot < MAX_LOG_LEN {
                        self.phase = Some(Phase::OpScan {
                            entry,
                            slot: next_slot,
                        });
                        format!("load {next_slot}")
                    } else {
                        self.finish_op(entry)
                    }
                } else {
                    self.finish_op(entry)
                }
            }
            Phase::OpSaveSelf { entry, slot: _ } => self.finish_op(entry),
        }
    }

    fn finish_op(&mut self, entry: Entry) -> String {
        self.next_op = entry.op_num.next();
        match entry.kind {
            OpKind::Put(_) => "done".to_owned(),
            OpKind::Take => {
                let (_k, r) = self.replay_for(entry.tid);
                format!("done {r}")
            }
        }
    }

    fn replay_for(&self, tid: ThreadId) -> (u8, u32) {
        let mut queue = VecDeque::new();
        let mut count: u8 = 0;
        let mut last_ret: u32 = 0;
        for entry in &self.log {
            match entry.kind {
                OpKind::Put(val) => {
                    queue.push_back(val);
                    if entry.tid == tid {
                        count = count.saturating_add(1);
                        last_ret = 0;
                    }
                }
                OpKind::Take => {
                    let popped = queue.pop_front().unwrap_or(0);
                    if entry.tid == tid {
                        count = count.saturating_add(1);
                        last_ret = popped;
                    }
                }
            }
        }
        (count, last_ret)
    }
}
