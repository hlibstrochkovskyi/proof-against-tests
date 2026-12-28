const W_GEN: u32 = 1;
const W_HELD_BASE: u32 = 10;
const W_ACK_BASE: u32 = 20;
const W_LOG0_BASE: u32 = 30;
const W_LOG1_BASE: u32 = 40;
const W_OBJ_ALLOC_BASE: u32 = 60;
const MAX_APPS: usize = 5;
const MAX_OBJECTS: u32 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Unset,
    App(AppId),
    Collector,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AppId(usize);

impl AppId {
    fn from_u32(val: u32) -> Self {
        let idx = usize::try_from(val).unwrap_or(0);
        if idx < MAX_APPS { Self(idx) } else { Self(0) }
    }

    fn word(self, base: u32) -> u32 {
        base.wrapping_add(u32::try_from(self.0).unwrap_or(0))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cmd {
    InitApp { id: AppId, apps: u32, objects: u32 },
    InitCollector { apps: u32, objects: u32 },
    Read { obj: u32, field: u32 },
    Write { obj: u32, field: u32, val: u32 },
    New,
    Drop { obj: u32 },
    Rest,
    Collect,
    ReplyOk,
    ReplyVal(u32),
}

fn parse_cmd(line: &str) -> Cmd {
    let mut parts = line.split_whitespace();
    let Some(first) = parts.next() else {
        return Cmd::Rest;
    };
    match first {
        "app" => {
            let id = parse_u32(parts.next());
            let apps = parse_u32(parts.next());
            let objects = parse_u32(parts.next());
            Cmd::InitApp {
                id: AppId::from_u32(id),
                apps,
                objects,
            }
        }
        "collector" => {
            let apps = parse_u32(parts.next());
            let objects = parse_u32(parts.next());
            Cmd::InitCollector { apps, objects }
        }
        "read" => {
            let obj = parse_u32(parts.next());
            let field = parse_u32(parts.next());
            Cmd::Read { obj, field }
        }
        "write" => {
            let obj = parse_u32(parts.next());
            let field = parse_u32(parts.next());
            let val = parse_u32(parts.next());
            Cmd::Write { obj, field, val }
        }
        "new" => Cmd::New,
        "drop" => Cmd::Drop {
            obj: parse_u32(parts.next()),
        },
        "rest" => Cmd::Rest,
        "collect" => Cmd::Collect,
        "ok" => Cmd::ReplyOk,
        other => {
            if let Ok(val) = other.parse::<u32>() {
                Cmd::ReplyVal(val)
            } else {
                Cmd::Rest
            }
        }
    }
}

fn parse_u32(s: Option<&str>) -> u32 {
    s.and_then(|v| v.parse::<u32>().ok()).unwrap_or(0)
}

fn bit(obj: u32) -> u32 {
    if obj > 0 && obj <= MAX_OBJECTS {
        1_u32.wrapping_shl(obj)
    } else {
        0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    AppInitStoreHeld,
    AppReadLoadGen {
        obj: u32,
        field: u32,
    },
    AppReadGet {
        epoch: u32,
        obj: u32,
        field: u32,
    },
    AppReadStoreLog {
        epoch: u32,
        val: u32,
    },
    AppReadStoreHeld {
        epoch: u32,
        val: u32,
    },
    AppReadAck {
        val: u32,
    },
    AppWriteLoadGen {
        obj: u32,
        field: u32,
        val: u32,
    },
    AppWriteStoreLog {
        epoch: u32,
        obj: u32,
        field: u32,
        val: u32,
    },
    AppWritePut {
        epoch: u32,
    },
    AppWriteAck,
    AppNewLoadGen,
    AppNewTake {
        epoch: u32,
    },
    AppNewStoreAlloc {
        epoch: u32,
        obj: u32,
    },
    AppNewStoreLog {
        epoch: u32,
        obj: u32,
    },
    AppNewStoreHeld {
        epoch: u32,
        obj: u32,
    },
    AppNewAck {
        obj: u32,
    },
    AppDropLoadGen {
        obj: u32,
    },
    AppDropStoreHeld {
        epoch: u32,
    },
    AppDropAck,
    AppRestLoadGen,
    AppRestClearLog {
        epoch: u32,
    },
    AppRestAck,
    ColBumpGen {
        first: bool,
    },
    ColWaitAck {
        target_epoch: u32,
        next_idx: u32,
        first: bool,
    },
    ColWaitPause {
        target_epoch: u32,
        first: bool,
    },
    ColReadHeld {
        next_idx: u32,
        first: bool,
    },
    ColReadLog {
        slot: u32,
        next_idx: u32,
        first: bool,
    },
    ColTraceGet0 {
        obj: u32,
    },
    ColTraceGet1 {
        obj: u32,
    },
    ColSweepLoadAlloc {
        obj: u32,
    },
    ColSweep {
        next_obj: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Machine {
    role: Role,
    apps: u32,
    objects: u32,
    held: u32,
    last_epoch: u32,
    log: [u32; 2],
    col_epoch: u32,
    seen_alloc: [u32; 17],
    pending_alloc: [u32; 17],
    marked: u32,
    work: u32,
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
            role: Role::Unset,
            apps: 0,
            objects: 0,
            held: bit(1),
            last_epoch: 0,
            log: [0; 2],
            col_epoch: 0,
            seen_alloc: [0; 17],
            pending_alloc: [0; 17],
            marked: 0,
            work: 0,
            phase: Phase::Idle,
        }
    }

    pub fn answer(&mut self, line: &str) -> String {
        let cmd = parse_cmd(line);
        let phase = self.phase;
        if phase == Phase::Idle {
            self.handle_request(cmd)
        } else {
            self.handle_reply(phase, cmd)
        }
    }

    fn handle_request(&mut self, cmd: Cmd) -> String {
        match cmd {
            Cmd::InitApp { id, apps, objects } => {
                self.role = Role::App(id);
                self.apps = apps;
                self.objects = objects;
                self.held = bit(1);
                self.phase = Phase::AppInitStoreHeld;
                format!("store {} {}", id.word(W_HELD_BASE), self.held)
            }
            Cmd::InitCollector { apps, objects } => {
                self.role = Role::Collector;
                self.apps = apps;
                self.objects = objects;
                "done".to_owned()
            }
            Cmd::Read { obj, field } => {
                self.phase = Phase::AppReadLoadGen { obj, field };
                format!("load {W_GEN}")
            }
            Cmd::Write { obj, field, val } => {
                self.phase = Phase::AppWriteLoadGen { obj, field, val };
                format!("load {W_GEN}")
            }
            Cmd::New => {
                self.phase = Phase::AppNewLoadGen;
                format!("load {W_GEN}")
            }
            Cmd::Drop { obj } => {
                self.phase = Phase::AppDropLoadGen { obj };
                format!("load {W_GEN}")
            }
            Cmd::Rest => {
                self.phase = Phase::AppRestLoadGen;
                format!("load {W_GEN}")
            }
            Cmd::Collect => {
                self.marked = bit(1);
                self.work = bit(1);
                self.col_epoch = self.col_epoch.wrapping_add(1);
                self.phase = Phase::ColBumpGen { first: true };
                format!("store {W_GEN} {}", self.col_epoch)
            }
            Cmd::ReplyOk | Cmd::ReplyVal(_) => "done".to_owned(),
        }
    }

    fn app_id(&self) -> AppId {
        match self.role {
            Role::App(id) => id,
            Role::Unset | Role::Collector => AppId(0),
        }
    }

    fn record_log(&mut self, epoch: u32, obj: u32) -> (u32, u32) {
        let slot = usize::try_from(epoch & 1).unwrap_or(0);
        if epoch != self.last_epoch {
            self.last_epoch = epoch;
            if let Some(entry) = self.log.get_mut(slot) {
                *entry = 0;
            }
        }
        let val = if let Some(entry) = self.log.get_mut(slot) {
            *entry |= bit(obj);
            *entry
        } else {
            0
        };
        let base = if slot == 0 { W_LOG0_BASE } else { W_LOG1_BASE };
        (self.app_id().word(base), val)
    }

    fn handle_reply(&mut self, phase: Phase, cmd: Cmd) -> String {
        let val = match cmd {
            Cmd::ReplyVal(v) => v,
            Cmd::ReplyOk
            | Cmd::InitApp { .. }
            | Cmd::InitCollector { .. }
            | Cmd::Read { .. }
            | Cmd::Write { .. }
            | Cmd::New
            | Cmd::Drop { .. }
            | Cmd::Rest
            | Cmd::Collect => 0,
        };

        match phase {
            Phase::Idle => "done".to_owned(),
            Phase::AppInitStoreHeld
            | Phase::AppWriteAck
            | Phase::AppDropAck
            | Phase::AppRestAck => {
                self.phase = Phase::Idle;
                "done".to_owned()
            }
            Phase::AppReadLoadGen { obj, field } => {
                self.phase = Phase::AppReadGet {
                    epoch: val,
                    obj,
                    field,
                };
                format!("get {obj} {field}")
            }
            Phase::AppReadGet { epoch, .. } => {
                if val == 0 {
                    self.phase = Phase::AppReadAck { val };
                    format!("store {} {epoch}", self.app_id().word(W_ACK_BASE))
                } else {
                    let (word, log_val) = self.record_log(epoch, val);
                    self.phase = Phase::AppReadStoreLog { epoch, val };
                    format!("store {word} {log_val}")
                }
            }
            Phase::AppReadStoreLog {
                epoch,
                val: read_val,
            } => {
                self.held |= bit(read_val);
                self.phase = Phase::AppReadStoreHeld {
                    epoch,
                    val: read_val,
                };
                format!("store {} {}", self.app_id().word(W_HELD_BASE), self.held)
            }
            Phase::AppReadStoreHeld {
                epoch,
                val: read_val,
            } => {
                self.phase = Phase::AppReadAck { val: read_val };
                format!("store {} {epoch}", self.app_id().word(W_ACK_BASE))
            }
            Phase::AppReadAck { val: read_val } => {
                self.phase = Phase::Idle;
                format!("done {read_val}")
            }
            Phase::AppWriteLoadGen {
                obj,
                field,
                val: write_val,
            } => {
                let epoch = val;
                if write_val == 0 {
                    self.phase = Phase::AppWritePut { epoch };
                    format!("put {obj} {field} {write_val}")
                } else {
                    let (word, log_val) = self.record_log(epoch, write_val);
                    self.phase = Phase::AppWriteStoreLog {
                        epoch,
                        obj,
                        field,
                        val: write_val,
                    };
                    format!("store {word} {log_val}")
                }
            }
            Phase::AppWriteStoreLog {
                epoch,
                obj,
                field,
                val: write_val,
            } => {
                self.phase = Phase::AppWritePut { epoch };
                format!("put {obj} {field} {write_val}")
            }
            Phase::AppWritePut { epoch } => {
                self.phase = Phase::AppWriteAck;
                format!("store {} {epoch}", self.app_id().word(W_ACK_BASE))
            }
            Phase::AppNewLoadGen => {
                self.phase = Phase::AppNewTake { epoch: val };
                "take".to_owned()
            }
            Phase::AppNewTake { epoch } => {
                let obj = val;
                self.phase = Phase::AppNewStoreAlloc { epoch, obj };
                format!("add {} 1", W_OBJ_ALLOC_BASE.wrapping_add(obj))
            }
            Phase::AppNewStoreAlloc { epoch, obj } => {
                let (word, log_val) = self.record_log(epoch, obj);
                self.phase = Phase::AppNewStoreLog { epoch, obj };
                format!("store {word} {log_val}")
            }
            Phase::AppNewStoreLog { epoch, obj } => {
                self.held |= bit(obj);
                self.phase = Phase::AppNewStoreHeld { epoch, obj };
                format!("store {} {}", self.app_id().word(W_HELD_BASE), self.held)
            }
            Phase::AppNewStoreHeld { epoch, obj } => {
                self.phase = Phase::AppNewAck { obj };
                format!("store {} {epoch}", self.app_id().word(W_ACK_BASE))
            }
            Phase::AppNewAck { obj } => {
                self.phase = Phase::Idle;
                format!("done {obj}")
            }
            Phase::AppDropLoadGen { obj } => {
                let epoch = val;
                if obj != 1 {
                    self.held &= !bit(obj);
                }
                self.phase = Phase::AppDropStoreHeld { epoch };
                format!("store {} {}", self.app_id().word(W_HELD_BASE), self.held)
            }
            Phase::AppDropStoreHeld { epoch } => {
                self.phase = Phase::AppDropAck;
                format!("store {} {epoch}", self.app_id().word(W_ACK_BASE))
            }
            Phase::AppRestLoadGen => {
                let epoch = val;
                let slot = usize::try_from(epoch & 1).unwrap_or(0);
                if epoch == self.last_epoch {
                    self.phase = Phase::AppRestAck;
                    format!("store {} {epoch}", self.app_id().word(W_ACK_BASE))
                } else {
                    self.last_epoch = epoch;
                    if let Some(entry) = self.log.get_mut(slot) {
                        *entry = 0;
                    }
                    let base = if slot == 0 { W_LOG0_BASE } else { W_LOG1_BASE };
                    self.phase = Phase::AppRestClearLog { epoch };
                    format!("store {} 0", self.app_id().word(base))
                }
            }
            Phase::AppRestClearLog { epoch } => {
                self.phase = Phase::AppRestAck;
                format!("store {} {epoch}", self.app_id().word(W_ACK_BASE))
            }
            Phase::ColBumpGen { first } => {
                let target_epoch = self.col_epoch;
                self.phase = Phase::ColWaitAck {
                    target_epoch,
                    next_idx: 1,
                    first,
                };
                format!("load {}", AppId::from_u32(0).word(W_ACK_BASE))
            }
            Phase::ColWaitAck {
                target_epoch,
                next_idx,
                first,
            } => {
                let diff = val.wrapping_sub(target_epoch);
                let acked = diff < (u32::MAX / 2);
                if !acked {
                    self.phase = Phase::ColWaitPause {
                        target_epoch,
                        first,
                    };
                    "pause".to_owned()
                } else if next_idx < self.apps {
                    self.phase = Phase::ColWaitAck {
                        target_epoch,
                        next_idx: next_idx.wrapping_add(1),
                        first,
                    };
                    format!("load {}", AppId::from_u32(next_idx).word(W_ACK_BASE))
                } else {
                    self.phase = Phase::ColReadHeld { next_idx: 1, first };
                    format!("load {}", AppId::from_u32(0).word(W_HELD_BASE))
                }
            }
            Phase::ColWaitPause {
                target_epoch,
                first,
            } => {
                self.phase = Phase::ColWaitAck {
                    target_epoch,
                    next_idx: 1,
                    first,
                };
                format!("load {}", AppId::from_u32(0).word(W_ACK_BASE))
            }
            Phase::ColReadHeld { next_idx, first } => {
                let new_bits = val & !self.marked;
                self.marked |= new_bits;
                self.work |= new_bits;
                if next_idx < self.apps {
                    self.phase = Phase::ColReadHeld {
                        next_idx: next_idx.wrapping_add(1),
                        first,
                    };
                    format!("load {}", AppId::from_u32(next_idx).word(W_HELD_BASE))
                } else if first {
                    self.trace_next(false)
                } else {
                    self.phase = Phase::ColReadLog {
                        slot: 0,
                        next_idx: 1,
                        first: false,
                    };
                    format!("load {}", AppId::from_u32(0).word(W_LOG0_BASE))
                }
            }
            Phase::ColReadLog {
                slot,
                next_idx,
                first,
            } => {
                let new_bits = val & !self.marked;
                self.marked |= new_bits;
                self.work |= new_bits;
                if next_idx < self.apps {
                    let base = if slot == 0 { W_LOG0_BASE } else { W_LOG1_BASE };
                    self.phase = Phase::ColReadLog {
                        slot,
                        next_idx: next_idx.wrapping_add(1),
                        first,
                    };
                    format!("load {}", AppId::from_u32(next_idx).word(base))
                } else if slot == 0 {
                    self.phase = Phase::ColReadLog {
                        slot: 1,
                        next_idx: 1,
                        first,
                    };
                    format!("load {}", AppId::from_u32(0).word(W_LOG1_BASE))
                } else {
                    self.trace_next(true)
                }
            }
            Phase::ColTraceGet0 { obj } => {
                if val != 0 {
                    let b = bit(val);
                    if (self.marked & b) == 0 {
                        self.marked |= b;
                        self.work |= b;
                    }
                }
                self.phase = Phase::ColTraceGet1 { obj };
                format!("get {obj} 1")
            }
            Phase::ColTraceGet1 { obj } => {
                if val != 0 {
                    let b = bit(val);
                    if (self.marked & b) == 0 {
                        self.marked |= b;
                        self.work |= b;
                    }
                }
                let _ = obj;
                self.trace_next(false)
            }
            Phase::ColSweepLoadAlloc { obj } => {
                let oi = usize::try_from(obj).unwrap_or(0);
                let prev = self.seen_alloc.get(oi).copied().unwrap_or(0);
                if val == prev {
                    self.sweep_from(obj.wrapping_add(1))
                } else {
                    if let Some(slot) = self.pending_alloc.get_mut(oi) {
                        *slot = val;
                    }
                    self.phase = Phase::ColSweep {
                        next_obj: obj.wrapping_add(1),
                    };
                    format!("free {obj}")
                }
            }
            Phase::ColSweep { next_obj } => {
                let oi = usize::try_from(next_obj.wrapping_sub(1)).unwrap_or(0);
                let pend = self.pending_alloc.get(oi).copied().unwrap_or(0);
                if let Some(slot) = self.seen_alloc.get_mut(oi) {
                    *slot = pend;
                }
                self.sweep_from(next_obj)
            }
        }
    }

    fn trace_next(&mut self, checked_log: bool) -> String {
        if self.work != 0 {
            let obj = self.work.trailing_zeros();
            self.work &= !bit(obj);
            self.phase = Phase::ColTraceGet0 { obj };
            return format!("get {obj} 0");
        }
        if !checked_log {
            self.col_epoch = self.col_epoch.wrapping_add(1);
            self.phase = Phase::ColBumpGen { first: false };
            return format!("store {W_GEN} {}", self.col_epoch);
        }
        self.sweep_from(2)
    }

    fn sweep_from(&mut self, start: u32) -> String {
        let mut obj = start;
        while obj <= self.objects {
            let b = bit(obj);
            if (self.marked & b) == 0 {
                self.phase = Phase::ColSweepLoadAlloc { obj };
                return format!("load {}", W_OBJ_ALLOC_BASE.wrapping_add(obj));
            }
            obj = obj.wrapping_add(1);
        }
        self.phase = Phase::Idle;
        "done".to_owned()
    }
}
