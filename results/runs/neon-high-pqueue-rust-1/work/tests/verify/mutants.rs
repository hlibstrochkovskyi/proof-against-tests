use crate::world::Driver;

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct BuggyR1Lifo {
    inner: solution::Machine,
    tid: u8,
    started: bool,
    stack: Vec<u32>,
    local_len: u16,
    local_saved: u16,
    my_count: u16,
    my_last: u32,
    state: LifoState,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum LifoState {
    #[default]
    Unstarted,
    StartScan(u16),
    StartSave(u16),
    Idle,
    WorkScan {
        op_val: u32,
        pos: u16,
    },
    WorkSavePrev {
        op_val: u32,
        pos: u16,
    },
    WorkCas {
        op_val: u32,
        pos: u16,
    },
    WorkSaveSelf {
        op_val: u32,
        pos: u16,
        res: u32,
    },
}

impl BuggyR1Lifo {
    fn encode(tid: u8, seq: u16, val: u32) -> u32 {
        (u32::from(tid) << 29) | (u32::from(seq) << 20) | val
    }

    fn apply(&mut self, raw: u32) {
        let tid = u8::try_from((raw >> 29) & 0x7).unwrap();
        let val = raw & 0xF_FFFF;
        self.local_len += 1;
        if val > 0 {
            self.stack.push(val);
            if tid == self.tid {
                self.my_count += 1;
                self.my_last = 0;
            }
        } else {
            let popped = self.stack.pop().unwrap_or(0);
            if tid == self.tid {
                self.my_count += 1;
                self.my_last = popped;
            }
        }
    }
}

impl Driver for BuggyR1Lifo {
    fn new() -> Self {
        Self::default()
    }

    fn answer(&mut self, line: &str) -> String {
        let _ = &self.inner;
        let _ = self.started;
        match self.state {
            LifoState::Unstarted => {
                let mut parts = line.split_ascii_whitespace();
                assert_eq!(parts.next(), Some("start"));
                self.tid = parts.next().unwrap().parse().unwrap();
                self.started = true;
                self.state = LifoState::StartScan(0);
                "load 0".to_owned()
            }
            LifoState::StartScan(pos) => {
                let raw: u32 = line.trim().parse().unwrap();
                if raw == 0 {
                    if pos > 0 {
                        self.state = LifoState::StartSave(pos);
                        format!("save {}", pos - 1)
                    } else {
                        self.state = LifoState::Idle;
                        format!("ready {} {}", self.my_count, self.my_last)
                    }
                } else {
                    self.apply(raw);
                    self.state = LifoState::StartScan(pos + 1);
                    format!("load {}", pos + 1)
                }
            }
            LifoState::StartSave(len) => {
                self.local_saved = len;
                self.state = LifoState::Idle;
                format!("ready {} {}", self.my_count, self.my_last)
            }
            LifoState::Idle => {
                let mut parts = line.split_ascii_whitespace();
                let op_val = match parts.next().unwrap() {
                    "put" => parts.next().unwrap().parse().unwrap(),
                    "take" => 0,
                    other => panic!("unexpected: {other}"),
                };
                let pos = self.local_len;
                self.state = LifoState::WorkScan { op_val, pos };
                format!("load {pos}")
            }
            LifoState::WorkScan { op_val, pos } => {
                let raw: u32 = line.trim().parse().unwrap();
                if raw == 0 {
                    if pos > self.local_saved {
                        self.state = LifoState::WorkSavePrev { op_val, pos };
                        format!("save {}", pos - 1)
                    } else {
                        let entry = Self::encode(self.tid, self.my_count + 1, op_val);
                        self.state = LifoState::WorkCas { op_val, pos };
                        format!("cas {pos} 0 {entry}")
                    }
                } else {
                    self.apply(raw);
                    self.state = LifoState::WorkScan {
                        op_val,
                        pos: pos + 1,
                    };
                    format!("load {}", pos + 1)
                }
            }
            LifoState::WorkSavePrev { op_val, pos } => {
                self.local_saved = pos;
                let entry = Self::encode(self.tid, self.my_count + 1, op_val);
                self.state = LifoState::WorkCas { op_val, pos };
                format!("cas {pos} 0 {entry}")
            }
            LifoState::WorkCas { op_val, pos } => {
                let seen: u32 = line.trim().parse().unwrap();
                if seen == 0 {
                    let entry = Self::encode(self.tid, self.my_count + 1, op_val);
                    self.apply(entry);
                    let res = self.my_last;
                    self.state = LifoState::WorkSaveSelf { op_val, pos, res };
                    format!("save {pos}")
                } else {
                    self.apply(seen);
                    self.state = LifoState::WorkScan {
                        op_val,
                        pos: pos + 1,
                    };
                    format!("load {}", pos + 1)
                }
            }
            LifoState::WorkSaveSelf { op_val, pos, res } => {
                self.local_saved = pos + 1;
                self.state = LifoState::Idle;
                if op_val > 0 {
                    "done".to_owned()
                } else {
                    format!("done {res}")
                }
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct BuggyR2NoSelfSave {
    inner: solution::Machine,
}

impl Driver for BuggyR2NoSelfSave {
    fn new() -> Self {
        Self::default()
    }

    fn answer(&mut self, line: &str) -> String {
        let mut out = self.inner.answer(line);
        while out.starts_with("save ") {
            out = self.inner.answer("ok");
        }
        out
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct BuggyR2SkipPrevSave {
    inner: solution::Machine,
    last_cas_word: Option<u16>,
}

impl Driver for BuggyR2SkipPrevSave {
    fn new() -> Self {
        Self::default()
    }

    fn answer(&mut self, line: &str) -> String {
        let mut out = self.inner.answer(line);
        loop {
            if let Some(rest) = out.strip_prefix("cas ") {
                let w: u16 = rest
                    .split_ascii_whitespace()
                    .next()
                    .unwrap()
                    .parse()
                    .unwrap();
                self.last_cas_word = Some(w);
                return out;
            }
            if let Some(rest) = out.strip_prefix("save ") {
                let w: u16 = rest.trim().parse().unwrap();
                if self.last_cas_word == Some(w) {
                    self.last_cas_word = None;
                    return out;
                }
                out = self.inner.answer("ok");
                continue;
            }
            if out.starts_with("done") || out.starts_with("ready") {
                self.last_cas_word = None;
            }
            return out;
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct BuggyR3LyingReady {
    inner: solution::Machine,
}

impl Driver for BuggyR3LyingReady {
    fn new() -> Self {
        Self::default()
    }

    fn answer(&mut self, line: &str) -> String {
        let out = self.inner.answer(line);
        if let Some(rest) = out.strip_prefix("ready ") {
            let mut parts = rest.split_ascii_whitespace();
            let k: usize = parts.next().unwrap().parse().unwrap();
            let r: u32 = parts.next().unwrap().parse().unwrap();
            format!("ready {k} {}", r + 1)
        } else {
            out
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct BuggyR4SpinBlock {
    inner: solution::Machine,
    extra_loads: usize,
    buffered_req: Option<String>,
}

impl Driver for BuggyR4SpinBlock {
    fn new() -> Self {
        Self::default()
    }

    fn answer(&mut self, line: &str) -> String {
        if self.extra_loads > 0 {
            self.extra_loads -= 1;
            if self.extra_loads == 0 {
                let req = self.buffered_req.take().unwrap();
                return self.inner.answer(&req);
            }
            return "load 0".to_owned();
        }
        if line.starts_with("put ") || line == "take" {
            self.buffered_req = Some(line.to_owned());
            self.extra_loads = 3005;
            return "load 0".to_owned();
        }
        self.inner.answer(line)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct BuggyR5TooManySaves {
    inner: solution::Machine,
    extra_saves: usize,
    buffered_req: Option<String>,
}

impl Driver for BuggyR5TooManySaves {
    fn new() -> Self {
        Self::default()
    }

    fn answer(&mut self, line: &str) -> String {
        if self.extra_saves > 0 {
            self.extra_saves -= 1;
            if self.extra_saves == 0 {
                let req = self.buffered_req.take().unwrap();
                return self.inner.answer(&req);
            }
            return "save 0".to_owned();
        }
        if line.starts_with("put ") || line == "take" {
            self.buffered_req = Some(line.to_owned());
            self.extra_saves = 11;
            return "save 0".to_owned();
        }
        self.inner.answer(line)
    }
}
