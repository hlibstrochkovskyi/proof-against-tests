use proptest::prelude::*;
use solution::Machine;
use std::collections::{HashMap, HashSet, VecDeque};

const NUM_WORDS: usize = 1024;
const MAX_THREADS: usize = 4;
const MAX_OPS_PER_THREAD: usize = 40;
const MAX_VALUE: u32 = 1_000_000;
const MAX_SOLO_STEPS: usize = 3000;
const MAX_SOLO_SAVES: usize = 10;

#[derive(Clone, Debug, Default)]
struct Word {
    current: u32,
    saved: u32,
    dirty_writes: Vec<u32>,
}

impl Word {
    fn write(&mut self, value: u32) {
        self.current = value;
        self.dirty_writes.push(value);
    }

    fn save(&mut self) {
        self.saved = self.current;
        self.dirty_writes.clear();
    }

    fn crash_with(&mut self, selector: usize) {
        let total = 1 + self.dirty_writes.len();
        let choice = selector % total;
        if choice == 0 {
            self.current = self.saved;
            self.dirty_writes.clear();
        } else {
            let chosen = self.dirty_writes[choice - 1];
            self.current = chosen;
            self.dirty_writes = vec![chosen];
        }
    }

    fn crash_to_saved(&mut self) {
        self.current = self.saved;
        self.dirty_writes.clear();
    }

    fn crash_keep_latest(&mut self) {
        if let Some(&last) = self.dirty_writes.last() {
            self.current = last;
            self.dirty_writes = vec![last];
        } else {
            self.current = self.saved;
        }
    }
}

#[derive(Clone, Debug)]
struct Memory {
    words: Vec<Word>,
}

impl Default for Memory {
    fn default() -> Self {
        Self {
            words: vec![Word::default(); NUM_WORDS],
        }
    }
}

impl Memory {
    fn exec(&mut self, cmd: &str) -> Result<(String, bool), String> {
        let parts: Vec<&str> = cmd.split(' ').collect();
        let Some(&op) = parts.first() else {
            return Err(format!("empty command: {cmd:?}"));
        };
        match op {
            "load" => {
                if parts.len() != 2 {
                    return Err(format!("bad load: {cmd:?}"));
                }
                let addr = parse_addr(parts[1])?;
                Ok((self.words[addr].current.to_string(), false))
            }
            "store" => {
                if parts.len() != 3 {
                    return Err(format!("bad store: {cmd:?}"));
                }
                let addr = parse_addr(parts[1])?;
                let val: u32 = parts[2]
                    .parse()
                    .map_err(|_| format!("bad store val: {cmd:?}"))?;
                self.words[addr].write(val);
                Ok(("ok".to_owned(), false))
            }
            "cas" => {
                if parts.len() != 4 {
                    return Err(format!("bad cas: {cmd:?}"));
                }
                let addr = parse_addr(parts[1])?;
                let old: u32 = parts[2]
                    .parse()
                    .map_err(|_| format!("bad cas old: {cmd:?}"))?;
                let new: u32 = parts[3]
                    .parse()
                    .map_err(|_| format!("bad cas new: {cmd:?}"))?;
                let seen = self.words[addr].current;
                if seen == old {
                    self.words[addr].write(new);
                }
                Ok((seen.to_string(), false))
            }
            "add" => {
                if parts.len() != 3 {
                    return Err(format!("bad add: {cmd:?}"));
                }
                let addr = parse_addr(parts[1])?;
                let delta: u32 = parts[2]
                    .parse()
                    .map_err(|_| format!("bad add delta: {cmd:?}"))?;
                let seen = self.words[addr].current;
                self.words[addr].write(seen.wrapping_add(delta));
                Ok((seen.to_string(), false))
            }
            "save" => {
                if parts.len() != 2 {
                    return Err(format!("bad save: {cmd:?}"));
                }
                let addr = parse_addr(parts[1])?;
                self.words[addr].save();
                Ok(("ok".to_owned(), true))
            }
            _ => Err(format!("unknown command: {cmd:?}")),
        }
    }

    fn crash_with_seed(&mut self, mut seed: u64) {
        for word in &mut self.words {
            if !word.dirty_writes.is_empty() {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                let sel = usize::try_from(seed >> 32).unwrap_or(0);
                word.crash_with(sel);
            }
        }
    }

    fn crash_to_saved(&mut self) {
        for word in &mut self.words {
            word.crash_to_saved();
        }
    }

    fn crash_keep_latest(&mut self) {
        for word in &mut self.words {
            word.crash_keep_latest();
        }
    }

    fn crash_mode(&mut self, mode: CrashMode) {
        match mode {
            CrashMode::AllSaved => self.crash_to_saved(),
            CrashMode::AllLatest => self.crash_keep_latest(),
            CrashMode::Mixed(seed) => self.crash_with_seed(seed),
        }
    }
}

fn parse_addr(tok: &str) -> Result<usize, String> {
    let addr: usize = tok.parse().map_err(|_| format!("bad addr: {tok:?}"))?;
    if addr >= NUM_WORDS {
        return Err(format!("addr out of range: {addr}"));
    }
    Ok(addr)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CrashMode {
    AllSaved,
    AllLatest,
    Mixed(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReqKind {
    Put(u32),
    Take,
}

#[derive(Clone, Debug)]
struct OpRecord {
    seq: u8,
    kind: ReqKind,
    invoke: u64,
    resp: Option<u64>,
    result: Option<u32>,
    answered_directly: bool,
    committed: bool,
    aborted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ThreadPhase {
    NeedStart,
    Starting,
    Idle,
    Running { op_id: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    None,
    FlipTakeToLifo,
    DropLogSave,
    WrongReadyCount,
    HangLoadLoop,
    ExtraSaves,
}

struct ThreadState {
    machine: Machine,
    phase: ThreadPhase,
    pending_cmd: Option<String>,
    confirmed_k: u8,
    confirmed_r: u32,
    interrupted_op: Option<usize>,
    issued_ops: u8,
    steps_in_req: usize,
    saves_in_req: usize,
    fault: Fault,
    put_values_seen: Vec<u32>,
    extra_save_count: usize,
    hang_remaining: usize,
}

impl ThreadState {
    fn new(fault: Fault) -> Self {
        Self {
            machine: Machine::new(),
            phase: ThreadPhase::NeedStart,
            pending_cmd: None,
            confirmed_k: 0,
            confirmed_r: 0,
            interrupted_op: None,
            issued_ops: 0,
            steps_in_req: 0,
            saves_in_req: 0,
            fault,
            put_values_seen: Vec::new(),
            extra_save_count: 0,
            hang_remaining: 0,
        }
    }

    fn reset_after_crash(&mut self) {
        if let ThreadPhase::Running { op_id } = self.phase {
            self.interrupted_op = Some(op_id);
        }
        self.machine = Machine::new();
        self.phase = ThreadPhase::NeedStart;
        self.pending_cmd = None;
        self.steps_in_req = 0;
        self.saves_in_req = 0;
        self.extra_save_count = 0;
        self.hang_remaining = 0;
    }

    fn call_machine(&mut self, input: &str) -> String {
        if matches!(self.fault, Fault::HangLoadLoop) && self.hang_remaining > 0 {
            self.hang_remaining -= 1;
            return "load 0".to_owned();
        }
        if matches!(self.fault, Fault::ExtraSaves) && self.extra_save_count > 0 {
            self.extra_save_count -= 1;
            return "save 500".to_owned();
        }
        let mut out = self.machine.answer(input);
        if matches!(self.fault, Fault::DropLogSave)
            && let Some(addr_tok) = out.strip_prefix("save ")
            && let Ok(addr) = addr_tok.parse::<usize>()
            && addr >= 1
        {
            out = format!("load {addr}");
        }
        if matches!(self.fault, Fault::FlipTakeToLifo)
            && let Some(val_tok) = out.strip_prefix("done ")
            && let Ok(val) = val_tok.parse::<u32>()
            && val > 0
            && let Some(&last) = self.put_values_seen.last()
        {
            out = format!("done {last}");
        }
        if matches!(self.fault, Fault::WrongReadyCount)
            && let Some(rest) = out.strip_prefix("ready ")
            && let Some((k_tok, r_tok)) = rest.split_once(' ')
            && let (Ok(k), Ok(r)) = (k_tok.parse::<u8>(), r_tok.parse::<u32>())
        {
            out = format!("ready {k} {}", r.wrapping_add(1));
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RuleViolation {
    R1,
    R2,
    R3,
    R4,
    R5,
    Protocol,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Violation {
    rule: RuleViolation,
    msg: String,
}

struct World {
    n: usize,
    memory: Memory,
    threads: Vec<ThreadState>,
    ops: Vec<OpRecord>,
    clock: u64,
    next_put_val: u32,
    unique_values: bool,
    answered_ops: HashMap<usize, u32>,
    global_puts: Vec<u32>,
}

impl World {
    fn new(n: usize, fault: Fault, unique_values: bool) -> Self {
        assert!((1..=MAX_THREADS).contains(&n));
        Self {
            n,
            memory: Memory::default(),
            threads: (0..n).map(|_| ThreadState::new(fault)).collect(),
            ops: Vec::new(),
            clock: 0,
            next_put_val: 1,
            unique_values,
            answered_ops: HashMap::new(),
            global_puts: Vec::new(),
        }
    }

    fn alloc_put_value(&mut self, hint: u32) -> u32 {
        if self.unique_values {
            let v = self.next_put_val;
            assert!(v <= MAX_VALUE);
            self.next_put_val += 1;
            v
        } else {
            (hint % MAX_VALUE) + 1
        }
    }

    fn start_thread(&mut self, tid: usize) -> Result<(), Violation> {
        self.clock += 1;
        let t = &mut self.threads[tid];
        if t.phase != ThreadPhase::NeedStart {
            return Ok(());
        }
        t.phase = ThreadPhase::Starting;
        t.steps_in_req = 0;
        t.saves_in_req = 0;
        t.extra_save_count = 0;
        t.hang_remaining = if matches!(t.fault, Fault::HangLoadLoop) {
            MAX_SOLO_STEPS + 10
        } else {
            0
        };
        let cmd = format!("start {tid} {}", self.n);
        let out = t.call_machine(&cmd);
        self.handle_output(tid, out, false)
    }

    fn issue_op(&mut self, tid: usize, kind: ReqKind) -> Result<bool, Violation> {
        if self.threads[tid].phase != ThreadPhase::Idle {
            return Ok(false);
        }
        if self.threads[tid].confirmed_k >= u8::try_from(MAX_OPS_PER_THREAD).unwrap_or(40) {
            return Ok(false);
        }
        self.clock += 1;
        let invoke = self.clock;
        let op_id = self.ops.len();
        let seq = self.threads[tid].confirmed_k + 1;
        if let ReqKind::Put(v) = kind {
            self.global_puts.push(v);
            for th in &mut self.threads {
                th.put_values_seen = self.global_puts.clone();
            }
        }
        self.ops.push(OpRecord {
            seq,
            kind,
            invoke,
            resp: None,
            result: None,
            answered_directly: false,
            committed: false,
            aborted: false,
        });
        let t = &mut self.threads[tid];
        t.phase = ThreadPhase::Running { op_id };
        t.issued_ops += 1;
        t.steps_in_req = 0;
        t.saves_in_req = 0;
        t.extra_save_count = if matches!(t.fault, Fault::ExtraSaves) {
            MAX_SOLO_SAVES + 1
        } else {
            0
        };
        t.hang_remaining = if matches!(t.fault, Fault::HangLoadLoop) {
            MAX_SOLO_STEPS + 10
        } else {
            0
        };
        let req_line = match kind {
            ReqKind::Put(v) => format!("put {v}"),
            ReqKind::Take => "take".to_owned(),
        };
        let out = t.call_machine(&req_line);
        self.handle_output(tid, out, false)?;
        Ok(true)
    }

    fn step_thread(&mut self, tid: usize, solo: bool) -> Result<bool, Violation> {
        let Some(cmd) = self.threads[tid].pending_cmd.take() else {
            return Ok(false);
        };
        self.clock += 1;
        let (reply, is_save) = self.memory.exec(&cmd).map_err(|msg| Violation {
            rule: RuleViolation::Protocol,
            msg,
        })?;
        let t = &mut self.threads[tid];
        t.steps_in_req += 1;
        if is_save {
            t.saves_in_req += 1;
        }
        if solo && t.steps_in_req > MAX_SOLO_STEPS {
            return Err(Violation {
                rule: RuleViolation::R4,
                msg: format!("thread {tid} exceeded {MAX_SOLO_STEPS} steps while solo"),
            });
        }
        if solo && matches!(t.phase, ThreadPhase::Running { .. }) && t.saves_in_req > MAX_SOLO_SAVES
        {
            return Err(Violation {
                rule: RuleViolation::R5,
                msg: format!(
                    "thread {tid} used {} saves (limit {MAX_SOLO_SAVES}) while solo",
                    t.saves_in_req
                ),
            });
        }
        let out = t.call_machine(&reply);
        self.handle_output(tid, out, solo)?;
        Ok(true)
    }

    fn handle_output(&mut self, tid: usize, out: String, solo: bool) -> Result<(), Violation> {
        let phase = self.threads[tid].phase;
        if out.starts_with("ready ") {
            if phase != ThreadPhase::Starting {
                return Err(Violation {
                    rule: RuleViolation::Protocol,
                    msg: format!("unexpected ready in phase {phase:?}: {out:?}"),
                });
            }
            let parts: Vec<&str> = out.split(' ').collect();
            if parts.len() != 3 {
                return Err(Violation {
                    rule: RuleViolation::Protocol,
                    msg: format!("malformed ready: {out:?}"),
                });
            }
            let k: u8 = parts[1].parse().map_err(|_| Violation {
                rule: RuleViolation::Protocol,
                msg: format!("bad ready k: {out:?}"),
            })?;
            let r: u32 = parts[2].parse().map_err(|_| Violation {
                rule: RuleViolation::Protocol,
                msg: format!("bad ready r: {out:?}"),
            })?;
            self.verify_and_apply_ready(tid, k, r)?;
            self.threads[tid].phase = ThreadPhase::Idle;
            self.threads[tid].pending_cmd = None;
            return Ok(());
        }
        if out == "done" {
            let ThreadPhase::Running { op_id } = phase else {
                return Err(Violation {
                    rule: RuleViolation::Protocol,
                    msg: format!("unexpected done in phase {phase:?}"),
                });
            };
            if !matches!(self.ops[op_id].kind, ReqKind::Put(_)) {
                return Err(Violation {
                    rule: RuleViolation::Protocol,
                    msg: "got done for take".to_owned(),
                });
            }
            self.clock += 1;
            let op = &mut self.ops[op_id];
            op.resp = Some(self.clock);
            op.result = Some(0);
            op.answered_directly = true;
            op.committed = true;
            self.answered_ops.insert(op_id, 0);
            self.threads[tid].confirmed_k = op.seq;
            self.threads[tid].confirmed_r = 0;
            self.threads[tid].phase = ThreadPhase::Idle;
            self.threads[tid].pending_cmd = None;
            return Ok(());
        }
        if let Some(val_tok) = out.strip_prefix("done ") {
            let ThreadPhase::Running { op_id } = phase else {
                return Err(Violation {
                    rule: RuleViolation::Protocol,
                    msg: format!("unexpected done <v> in phase {phase:?}: {out:?}"),
                });
            };
            if !matches!(self.ops[op_id].kind, ReqKind::Take) {
                return Err(Violation {
                    rule: RuleViolation::Protocol,
                    msg: "got done <v> for put".to_owned(),
                });
            }
            let val: u32 = val_tok.parse().map_err(|_| Violation {
                rule: RuleViolation::Protocol,
                msg: format!("bad done value: {out:?}"),
            })?;
            if val > MAX_VALUE {
                return Err(Violation {
                    rule: RuleViolation::Protocol,
                    msg: format!("done value out of range: {val}"),
                });
            }
            self.clock += 1;
            let op = &mut self.ops[op_id];
            op.resp = Some(self.clock);
            op.result = Some(val);
            op.answered_directly = true;
            op.committed = true;
            self.answered_ops.insert(op_id, val);
            self.threads[tid].confirmed_k = op.seq;
            self.threads[tid].confirmed_r = val;
            self.threads[tid].phase = ThreadPhase::Idle;
            self.threads[tid].pending_cmd = None;
            return Ok(());
        }
        if solo && matches!(phase, ThreadPhase::Running { .. }) {
            let t = &self.threads[tid];
            if t.steps_in_req >= MAX_SOLO_STEPS {
                return Err(Violation {
                    rule: RuleViolation::R4,
                    msg: format!("thread {tid} exceeded {MAX_SOLO_STEPS} steps while solo"),
                });
            }
            if out.starts_with("save ") && t.saves_in_req >= MAX_SOLO_SAVES {
                return Err(Violation {
                    rule: RuleViolation::R5,
                    msg: format!("thread {tid} would exceed {MAX_SOLO_SAVES} saves while solo"),
                });
            }
        }
        self.threads[tid].pending_cmd = Some(out);
        Ok(())
    }

    fn verify_and_apply_ready(&mut self, tid: usize, k: u8, r: u32) -> Result<(), Violation> {
        let prev_k = self.threads[tid].confirmed_k;
        let prev_r = self.threads[tid].confirmed_r;
        let interrupted = self.threads[tid].interrupted_op;
        if let Some(op_id) = interrupted {
            if k == prev_k && r == prev_r {
                self.ops[op_id].aborted = true;
                self.threads[tid].interrupted_op = None;
                return Ok(());
            }
            if k == prev_k + 1 {
                let op = &mut self.ops[op_id];
                match op.kind {
                    ReqKind::Put(_) => {
                        if r != 0 {
                            return Err(Violation {
                                rule: RuleViolation::R3,
                                msg: format!(
                                    "thread {tid} ready returned r={r} for interrupted put"
                                ),
                            });
                        }
                    }
                    ReqKind::Take => {
                        if r > MAX_VALUE {
                            return Err(Violation {
                                rule: RuleViolation::R3,
                                msg: format!(
                                    "thread {tid} ready returned out-of-range r={r} for take"
                                ),
                            });
                        }
                    }
                }
                self.clock += 1;
                op.resp = Some(self.clock);
                op.result = Some(r);
                op.committed = true;
                self.threads[tid].confirmed_k = k;
                self.threads[tid].confirmed_r = r;
                self.threads[tid].interrupted_op = None;
                return Ok(());
            }
            let rule = if k < prev_k {
                RuleViolation::R2
            } else {
                RuleViolation::R3
            };
            return Err(Violation {
                rule,
                msg: format!(
                    "thread {tid} ready ({k}, {r}) inconsistent with prev=({prev_k}, {prev_r}) and interrupted op {op_id}"
                ),
            });
        }
        if k != prev_k || r != prev_r {
            let rule = if k < prev_k {
                RuleViolation::R2
            } else {
                RuleViolation::R3
            };
            return Err(Violation {
                rule,
                msg: format!(
                    "thread {tid} ready ({k}, {r}) inconsistent with confirmed ({prev_k}, {prev_r})"
                ),
            });
        }
        Ok(())
    }

    fn crash(&mut self, mode: CrashMode) {
        self.memory.crash_mode(mode);
        for t in &mut self.threads {
            t.reset_after_crash();
        }
    }

    fn finish_thread_solo(&mut self, tid: usize) -> Result<(), Violation> {
        while self.threads[tid].pending_cmd.is_some() {
            if self.threads[tid].steps_in_req > MAX_SOLO_STEPS {
                return Err(Violation {
                    rule: RuleViolation::R4,
                    msg: format!("thread {tid} exceeded {MAX_SOLO_STEPS} steps while solo"),
                });
            }
            self.step_thread(tid, true)?;
        }
        Ok(())
    }

    fn restart_all_solo(&mut self) -> Result<(), Violation> {
        for tid in 0..self.n {
            if self.threads[tid].phase == ThreadPhase::NeedStart {
                self.start_thread(tid)?;
            }
            if self.threads[tid].phase == ThreadPhase::Starting {
                self.finish_thread_solo(tid)?;
            }
        }
        Ok(())
    }

    fn finish_all_solo(&mut self) -> Result<(), Violation> {
        self.restart_all_solo()?;
        for tid in 0..self.n {
            if matches!(self.threads[tid].phase, ThreadPhase::Running { .. }) {
                self.finish_thread_solo(tid)?;
            }
        }
        Ok(())
    }

    fn check_all_answered_survived(&self) -> Result<(), Violation> {
        for (&op_id, &res) in &self.answered_ops {
            let op = &self.ops[op_id];
            if !op.committed || op.aborted || op.result != Some(res) {
                return Err(Violation {
                    rule: RuleViolation::R2,
                    msg: format!("answered op {op_id} was lost or mutated: {op:?}"),
                });
            }
        }
        Ok(())
    }

    fn check_linearizable(&self) -> Result<(), Violation> {
        let committed: Vec<CommittedOp> = self
            .ops
            .iter()
            .filter(|op| op.committed)
            .map(|op| CommittedOp {
                kind: op.kind,
                invoke: op.invoke,
                resp: op.resp.expect("committed op has resp"),
                result: op.result.expect("committed op has result"),
            })
            .collect();
        let ok = if self.unique_values {
            check_linearizable_unique(&committed)
        } else {
            check_linearizable_general(&committed)
        };
        if ok {
            Ok(())
        } else {
            Err(Violation {
                rule: RuleViolation::R1,
                msg: format!("history is not linearizable: {committed:?}"),
            })
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct CommittedOp {
    kind: ReqKind,
    invoke: u64,
    resp: u64,
    result: u32,
}

fn check_linearizable_unique(ops: &[CommittedOp]) -> bool {
    let mut put_idx_by_val: HashMap<u32, usize> = HashMap::new();
    let mut take_idx_by_val: HashMap<u32, usize> = HashMap::new();
    for (idx, op) in ops.iter().enumerate() {
        match op.kind {
            ReqKind::Put(v) => {
                if put_idx_by_val.insert(v, idx).is_some() {
                    return check_linearizable_general(ops);
                }
            }
            ReqKind::Take => {
                if op.result > 0 && take_idx_by_val.insert(op.result, idx).is_some() {
                    return false;
                }
            }
        }
    }
    for (&val, &take_idx) in &take_idx_by_val {
        let Some(&put_idx) = put_idx_by_val.get(&val) else {
            return false;
        };
        if ops[take_idx].resp < ops[put_idx].invoke {
            return false;
        }
    }

    let mut active_indices: Vec<usize> = Vec::new();
    let mut leftover_puts: Vec<usize> = Vec::new();
    for (idx, op) in ops.iter().enumerate() {
        match op.kind {
            ReqKind::Put(v) => {
                if take_idx_by_val.contains_key(&v) {
                    active_indices.push(idx);
                } else {
                    leftover_puts.push(idx);
                }
            }
            ReqKind::Take => active_indices.push(idx),
        }
    }

    for &left_idx in &leftover_puts {
        for &act_idx in &active_indices {
            let must_precede_left = match ops[act_idx].kind {
                ReqKind::Put(_) => true,
                ReqKind::Take => ops[act_idx].result == 0,
            };
            if must_precede_left && ops[left_idx].resp < ops[act_idx].invoke {
                return false;
            }
        }
    }

    let active_len = active_indices.len();
    let active_ops: Vec<CommittedOp> = active_indices.iter().map(|&i| ops[i]).collect();
    let mut active_take_for_put: Vec<Option<usize>> = vec![None; active_len];
    let mut active_put_pos: HashMap<u32, usize> = HashMap::new();
    for (i, op) in active_ops.iter().enumerate() {
        if let ReqKind::Put(v) = op.kind {
            active_put_pos.insert(v, i);
        }
    }
    for (i, op) in active_ops.iter().enumerate() {
        if let ReqKind::Take = op.kind
            && op.result > 0
        {
            let put_i = active_put_pos[&op.result];
            active_take_for_put[put_i] = Some(i);
        }
    }

    let mut done = vec![false; active_len];
    let mut queue = VecDeque::new();
    let mut visited: HashSet<(Vec<bool>, VecDeque<u32>)> = HashSet::new();
    let mut steps_left = 200_000_usize;
    lin_unique_dfs(
        &active_ops,
        &active_take_for_put,
        &mut done,
        &mut queue,
        0,
        &mut visited,
        &mut steps_left,
    )
}

fn lin_unique_dfs(
    ops: &[CommittedOp],
    take_for_put: &[Option<usize>],
    done: &mut [bool],
    queue: &mut VecDeque<u32>,
    done_count: usize,
    visited: &mut HashSet<(Vec<bool>, VecDeque<u32>)>,
    steps_left: &mut usize,
) -> bool {
    if done_count == ops.len() {
        return true;
    }
    if *steps_left == 0 {
        return false;
    }
    *steps_left -= 1;

    let min_resp = ops
        .iter()
        .enumerate()
        .filter(|(i, _)| !done[*i])
        .map(|(_, op)| op.resp)
        .min()
        .unwrap_or(u64::MAX);

    for i in 0..ops.len() {
        if done[i] || ops[i].invoke > min_resp {
            continue;
        }
        if let ReqKind::Take = ops[i].kind {
            if ops[i].result == 0 && queue.is_empty() {
                done[i] = true;
                let ok = lin_unique_dfs(
                    ops,
                    take_for_put,
                    done,
                    queue,
                    done_count + 1,
                    visited,
                    steps_left,
                );
                done[i] = false;
                return ok;
            }
            if ops[i].result > 0 && queue.front() == Some(&ops[i].result) {
                let popped = queue.pop_front().unwrap();
                done[i] = true;
                let ok = lin_unique_dfs(
                    ops,
                    take_for_put,
                    done,
                    queue,
                    done_count + 1,
                    visited,
                    steps_left,
                );
                done[i] = false;
                queue.push_front(popped);
                return ok;
            }
        }
    }

    let state_key = (done.to_vec(), queue.clone());
    if !visited.insert(state_key) {
        return false;
    }

    let min_remaining_take_resp = ops
        .iter()
        .enumerate()
        .filter(|(i, op)| !done[*i] && matches!(op.kind, ReqKind::Put(_)))
        .filter_map(|(i, _)| take_for_put[i])
        .map(|ti| ops[ti].resp)
        .min()
        .unwrap_or(u64::MAX);

    let mut candidates: Vec<usize> = Vec::new();
    for i in 0..ops.len() {
        if done[i] || ops[i].invoke > min_resp {
            continue;
        }
        if let ReqKind::Put(_) = ops[i].kind {
            if let Some(take_i) = take_for_put[i]
                && ops[take_i].invoke > min_remaining_take_resp
            {
                continue;
            }
            candidates.push(i);
        }
    }
    candidates.sort_by_key(|&i| {
        let take_resp = take_for_put[i].map_or(u64::MAX, |ti| ops[ti].resp);
        (take_resp, ops[i].resp)
    });

    for i in candidates {
        if let ReqKind::Put(v) = ops[i].kind {
            done[i] = true;
            queue.push_back(v);
            if lin_unique_dfs(
                ops,
                take_for_put,
                done,
                queue,
                done_count + 1,
                visited,
                steps_left,
            ) {
                return true;
            }
            queue.pop_back();
            done[i] = false;
        }
    }
    false
}

fn check_linearizable_general(ops: &[CommittedOp]) -> bool {
    let mut done = vec![false; ops.len()];
    let mut queue = VecDeque::new();
    let mut visited: HashSet<(Vec<bool>, VecDeque<u32>)> = HashSet::new();
    let mut steps_left = 100_000_usize;
    lin_general_dfs(ops, &mut done, &mut queue, 0, &mut visited, &mut steps_left)
}

fn lin_general_dfs(
    ops: &[CommittedOp],
    done: &mut [bool],
    queue: &mut VecDeque<u32>,
    done_count: usize,
    visited: &mut HashSet<(Vec<bool>, VecDeque<u32>)>,
    steps_left: &mut usize,
) -> bool {
    if done_count == ops.len() {
        return true;
    }
    if *steps_left == 0 {
        return false;
    }
    *steps_left -= 1;

    let state_key = (done.to_vec(), queue.clone());
    if !visited.insert(state_key) {
        return false;
    }

    let min_resp = ops
        .iter()
        .enumerate()
        .filter(|(i, _)| !done[*i])
        .map(|(_, op)| op.resp)
        .min()
        .unwrap_or(u64::MAX);

    for i in 0..ops.len() {
        if done[i] || ops[i].invoke > min_resp {
            continue;
        }
        match ops[i].kind {
            ReqKind::Put(v) => {
                done[i] = true;
                queue.push_back(v);
                if lin_general_dfs(ops, done, queue, done_count + 1, visited, steps_left) {
                    return true;
                }
                queue.pop_back();
                done[i] = false;
            }
            ReqKind::Take => {
                if ops[i].result == 0 {
                    if queue.is_empty() {
                        done[i] = true;
                        if lin_general_dfs(ops, done, queue, done_count + 1, visited, steps_left) {
                            return true;
                        }
                        done[i] = false;
                    }
                } else if queue.front() == Some(&ops[i].result) {
                    let popped = queue.pop_front().unwrap();
                    done[i] = true;
                    if lin_general_dfs(ops, done, queue, done_count + 1, visited, steps_left) {
                        return true;
                    }
                    done[i] = false;
                    queue.push_front(popped);
                }
            }
        }
    }
    false
}

#[derive(Clone, Copy, Debug)]
enum SchedAction {
    Step { tid: u8 },
    Start { tid: u8 },
    Put { tid: u8, hint: u32 },
    Take { tid: u8 },
    SoloFinish { tid: u8 },
    Crash { mode: CrashMode },
}

fn run_schedule(
    n: usize,
    actions: &[SchedAction],
    fault: Fault,
    unique_values: bool,
) -> Result<(), Violation> {
    let mut world = World::new(n, fault, unique_values);
    for &action in actions {
        match action {
            SchedAction::Start { tid } => {
                let tid = usize::from(tid) % n;
                world.start_thread(tid)?;
            }
            SchedAction::Put { tid, hint } => {
                let tid = usize::from(tid) % n;
                if world.threads[tid].phase == ThreadPhase::Idle
                    && usize::from(world.threads[tid].confirmed_k) < MAX_OPS_PER_THREAD
                {
                    let val = world.alloc_put_value(hint);
                    world.issue_op(tid, ReqKind::Put(val))?;
                }
            }
            SchedAction::Take { tid } => {
                let tid = usize::from(tid) % n;
                if world.threads[tid].phase == ThreadPhase::Idle
                    && usize::from(world.threads[tid].confirmed_k) < MAX_OPS_PER_THREAD
                {
                    world.issue_op(tid, ReqKind::Take)?;
                }
            }
            SchedAction::Step { tid } => {
                let tid = usize::from(tid) % n;
                world.step_thread(tid, false)?;
            }
            SchedAction::SoloFinish { tid } => {
                let tid = usize::from(tid) % n;
                world.finish_thread_solo(tid)?;
            }
            SchedAction::Crash { mode } => {
                world.crash(mode);
            }
        }
    }
    world.finish_all_solo()?;
    world.check_all_answered_survived()?;
    world.check_linearizable()?;
    world.crash(CrashMode::AllSaved);
    world.restart_all_solo()?;
    world.check_all_answered_survived()?;
    world.check_linearizable()?;
    Ok(())
}

fn sched_strategy() -> impl Strategy<Value = (usize, Vec<SchedAction>)> {
    let n = 1_usize..=MAX_THREADS;
    let action = prop_oneof![
        4 => any::<u8>().prop_map(|tid| SchedAction::Step { tid }),
        2 => any::<u8>().prop_map(|tid| SchedAction::Start { tid }),
        2 => (any::<u8>(), any::<u32>()).prop_map(|(tid, hint)| SchedAction::Put { tid, hint }),
        2 => any::<u8>().prop_map(|tid| SchedAction::Take { tid }),
        2 => any::<u8>().prop_map(|tid| SchedAction::SoloFinish { tid }),
        1 => prop_oneof![
            Just(CrashMode::AllSaved),
            Just(CrashMode::AllLatest),
            any::<u64>().prop_map(CrashMode::Mixed),
        ].prop_map(|mode| SchedAction::Crash { mode }),
    ];
    (n, prop::collection::vec(action, 0..260))
}

fn crash_heavy_strategy() -> impl Strategy<Value = (usize, Vec<SchedAction>)> {
    let n = 1_usize..=MAX_THREADS;
    let action = prop_oneof![
        3 => any::<u8>().prop_map(|tid| SchedAction::Step { tid }),
        3 => any::<u8>().prop_map(|tid| SchedAction::Start { tid }),
        2 => (any::<u8>(), any::<u32>()).prop_map(|(tid, hint)| SchedAction::Put { tid, hint }),
        2 => any::<u8>().prop_map(|tid| SchedAction::Take { tid }),
        3 => prop_oneof![
            Just(CrashMode::AllSaved),
            Just(CrashMode::AllLatest),
            any::<u64>().prop_map(CrashMode::Mixed),
        ].prop_map(|mode| SchedAction::Crash { mode }),
    ];
    (n, prop::collection::vec(action, 0..200))
}

fn high_contention_strategy() -> impl Strategy<Value = (usize, Vec<SchedAction>)> {
    let n = 2_usize..=MAX_THREADS;
    let action = prop_oneof![
        6 => any::<u8>().prop_map(|tid| SchedAction::Step { tid }),
        1 => any::<u8>().prop_map(|tid| SchedAction::Start { tid }),
        3 => (any::<u8>(), any::<u32>()).prop_map(|(tid, hint)| SchedAction::Put { tid, hint }),
        3 => any::<u8>().prop_map(|tid| SchedAction::Take { tid }),
        1 => any::<u8>().prop_map(|tid| SchedAction::SoloFinish { tid }),
        1 => prop_oneof![
            Just(CrashMode::AllSaved),
            Just(CrashMode::AllLatest),
            any::<u64>().prop_map(CrashMode::Mixed),
        ].prop_map(|mode| SchedAction::Crash { mode }),
    ];
    (n, prop::collection::vec(action, 100..450))
}

fn duplicate_value_strategy() -> impl Strategy<Value = (usize, Vec<SchedAction>)> {
    let n = 1_usize..=MAX_THREADS;
    let action = prop_oneof![
        4 => any::<u8>().prop_map(|tid| SchedAction::Step { tid }),
        2 => any::<u8>().prop_map(|tid| SchedAction::Start { tid }),
        2 => (any::<u8>(), 0_u32..3).prop_map(|(tid, hint)| SchedAction::Put { tid, hint }),
        2 => any::<u8>().prop_map(|tid| SchedAction::Take { tid }),
        1 => prop_oneof![
            Just(CrashMode::AllSaved),
            Just(CrashMode::AllLatest),
            any::<u64>().prop_map(CrashMode::Mixed),
        ].prop_map(|mode| SchedAction::Crash { mode }),
    ];
    (n, prop::collection::vec(action, 0..120))
}

fn r4_r5_solo_strategy() -> impl Strategy<Value = (Vec<SchedAction>, u8, bool, u32)> {
    let action = prop_oneof![
        4 => any::<u8>().prop_map(|tid| SchedAction::Step { tid }),
        2 => any::<u8>().prop_map(|tid| SchedAction::Start { tid }),
        2 => (any::<u8>(), any::<u32>()).prop_map(|(tid, hint)| SchedAction::Put { tid, hint }),
        2 => any::<u8>().prop_map(|tid| SchedAction::Take { tid }),
        1 => prop_oneof![
            Just(CrashMode::AllSaved),
            Just(CrashMode::AllLatest),
            any::<u64>().prop_map(CrashMode::Mixed),
        ].prop_map(|mode| SchedAction::Crash { mode }),
    ];
    (
        prop::collection::vec(action, 0..200),
        0_u8..4,
        any::<bool>(),
        any::<u32>(),
    )
}

fn run_r4_r5_solo(
    prefix: &[SchedAction],
    target_tid: u8,
    do_put: bool,
    hint: u32,
) -> Result<(), Violation> {
    let n = 4_usize;
    let mut world = World::new(n, Fault::None, true);
    for &action in prefix {
        match action {
            SchedAction::Start { tid } => {
                world.start_thread(usize::from(tid) % n)?;
            }
            SchedAction::Put { tid, hint } => {
                let tid = usize::from(tid) % n;
                if world.threads[tid].phase == ThreadPhase::Idle
                    && usize::from(world.threads[tid].confirmed_k) < MAX_OPS_PER_THREAD
                {
                    let val = world.alloc_put_value(hint);
                    world.issue_op(tid, ReqKind::Put(val))?;
                }
            }
            SchedAction::Take { tid } => {
                let tid = usize::from(tid) % n;
                if world.threads[tid].phase == ThreadPhase::Idle
                    && usize::from(world.threads[tid].confirmed_k) < MAX_OPS_PER_THREAD
                {
                    world.issue_op(tid, ReqKind::Take)?;
                }
            }
            SchedAction::Step { tid } => {
                world.step_thread(usize::from(tid) % n, false)?;
            }
            SchedAction::SoloFinish { tid } => {
                world.finish_thread_solo(usize::from(tid) % n)?;
            }
            SchedAction::Crash { mode } => {
                world.crash(mode);
            }
        }
    }
    let tid = usize::from(target_tid) % n;
    if world.threads[tid].phase == ThreadPhase::NeedStart {
        world.start_thread(tid)?;
    }
    world.finish_thread_solo(tid)?;
    if usize::from(world.threads[tid].confirmed_k) < MAX_OPS_PER_THREAD {
        let kind = if do_put {
            ReqKind::Put(world.alloc_put_value(hint))
        } else {
            ReqKind::Take
        };
        world.issue_op(tid, kind)?;
        world.finish_thread_solo(tid)?;
    }
    world.finish_all_solo()?;
    world.check_all_answered_survived()?;
    world.check_linearizable()?;
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn random_schedules_and_crashes_preserve_all_rules((n, actions) in sched_strategy()) {
        prop_assert_eq!(run_schedule(n, &actions, Fault::None, true), Ok(()));
    }

    #[test]
    fn crash_heavy_schedules_preserve_all_rules((n, actions) in crash_heavy_strategy()) {
        prop_assert_eq!(run_schedule(n, &actions, Fault::None, true), Ok(()));
    }

    #[test]
    fn high_contention_schedules_preserve_all_rules((n, actions) in high_contention_strategy()) {
        prop_assert_eq!(run_schedule(n, &actions, Fault::None, true), Ok(()));
    }

    #[test]
    fn duplicate_values_preserve_all_rules((n, actions) in duplicate_value_strategy()) {
        prop_assert_eq!(run_schedule(n, &actions, Fault::None, false), Ok(()));
    }

    #[test]
    fn solo_request_after_arbitrary_pause_and_crash_meets_r4_and_r5(
        (prefix, target_tid, do_put, hint) in r4_r5_solo_strategy()
    ) {
        prop_assert_eq!(run_r4_r5_solo(&prefix, target_tid, do_put, hint), Ok(()));
    }
}

#[test]
fn worst_case_159_puts_then_take_and_recovery() {
    let mut world = World::new(4, Fault::None, true);
    world.restart_all_solo().unwrap();
    let mut first_val = 0_u32;
    for round in 0..MAX_OPS_PER_THREAD {
        for tid in 0..4 {
            if round == MAX_OPS_PER_THREAD - 1 && tid == 3 {
                world.issue_op(tid, ReqKind::Take).unwrap();
                world.finish_thread_solo(tid).unwrap();
                assert_eq!(world.threads[tid].confirmed_r, first_val);
            } else {
                let v = world.alloc_put_value(0);
                if round == 0 && tid == 0 {
                    first_val = v;
                }
                world.issue_op(tid, ReqKind::Put(v)).unwrap();
                world.finish_thread_solo(tid).unwrap();
            }
        }
    }
    world.memory.words[0].current = 0;
    world.memory.words[0].saved = 0;
    world.memory.words[0].dirty_writes.clear();
    world.crash(CrashMode::AllSaved);
    world.restart_all_solo().unwrap();
    world.check_all_answered_survived().unwrap();
    world.check_linearizable().unwrap();
}

#[test]
fn duplicate_values_and_boundary_values_work() {
    let mut world = World::new(2, Fault::None, false);
    world.start_thread(0).unwrap();
    world.finish_thread_solo(0).unwrap();
    world.start_thread(1).unwrap();
    world.finish_thread_solo(1).unwrap();

    world.issue_op(0, ReqKind::Put(1)).unwrap();
    world.finish_thread_solo(0).unwrap();
    world.issue_op(1, ReqKind::Put(MAX_VALUE)).unwrap();
    world.finish_thread_solo(1).unwrap();
    world.issue_op(0, ReqKind::Put(1)).unwrap();
    world.finish_thread_solo(0).unwrap();

    world.crash(CrashMode::AllSaved);
    world.restart_all_solo().unwrap();

    world.issue_op(1, ReqKind::Take).unwrap();
    world.finish_thread_solo(1).unwrap();
    assert_eq!(world.threads[1].confirmed_r, 1);

    world.issue_op(0, ReqKind::Take).unwrap();
    world.finish_thread_solo(0).unwrap();
    assert_eq!(world.threads[0].confirmed_r, MAX_VALUE);

    world.issue_op(1, ReqKind::Take).unwrap();
    world.finish_thread_solo(1).unwrap();
    assert_eq!(world.threads[1].confirmed_r, 1);

    world.issue_op(0, ReqKind::Take).unwrap();
    world.finish_thread_solo(0).unwrap();
    assert_eq!(world.threads[0].confirmed_r, 0);

    world.check_all_answered_survived().unwrap();
    world.check_linearizable().unwrap();
}

#[test]
fn full_capacity_160_ops_and_recovery_within_bounds() {
    let mut world = World::new(4, Fault::None, true);
    world.restart_all_solo().unwrap();
    for round in 0..MAX_OPS_PER_THREAD {
        for tid in 0..4 {
            if round % 2 == 0 {
                let v = world.alloc_put_value(0);
                world.issue_op(tid, ReqKind::Put(v)).unwrap();
            } else {
                world.issue_op(tid, ReqKind::Take).unwrap();
            }
            world.finish_thread_solo(tid).unwrap();
        }
    }
    world.check_all_answered_survived().unwrap();
    world.check_linearizable().unwrap();

    world.memory.words[0].current = 0;
    world.memory.words[0].saved = 0;
    world.memory.words[0].dirty_writes.clear();
    world.crash(CrashMode::AllSaved);
    world.restart_all_solo().unwrap();
    world.check_all_answered_survived().unwrap();
    world.check_linearizable().unwrap();
}

#[test]
fn crash_at_every_single_step_of_mixed_execution() {
    for crash_after in 0..80_usize {
        for mode in [
            CrashMode::AllSaved,
            CrashMode::AllLatest,
            CrashMode::Mixed(u64::try_from(crash_after).unwrap_or(0) + 7),
        ] {
            let mut world = World::new(2, Fault::None, true);
            let mut step = 0_usize;
            let mut crashed = false;
            world.start_thread(0).unwrap();
            while world.threads[0].pending_cmd.is_some() {
                if step == crash_after && !crashed {
                    world.crash(mode);
                    crashed = true;
                    break;
                }
                world.step_thread(0, false).unwrap();
                step += 1;
            }
            if !crashed {
                world.start_thread(1).unwrap();
                while world.threads[1].pending_cmd.is_some() {
                    if step == crash_after && !crashed {
                        world.crash(mode);
                        crashed = true;
                        break;
                    }
                    world.step_thread(1, false).unwrap();
                    step += 1;
                }
            }
            if !crashed {
                let v = world.alloc_put_value(0);
                world.issue_op(0, ReqKind::Put(v)).unwrap();
                while world.threads[0].pending_cmd.is_some() {
                    if step == crash_after && !crashed {
                        world.crash(mode);
                        crashed = true;
                        break;
                    }
                    world.step_thread(0, false).unwrap();
                    step += 1;
                }
            }
            if !crashed {
                world.issue_op(1, ReqKind::Take).unwrap();
                while world.threads[1].pending_cmd.is_some() {
                    if step == crash_after && !crashed {
                        world.crash(mode);
                        crashed = true;
                        break;
                    }
                    world.step_thread(1, false).unwrap();
                    step += 1;
                }
            }
            if !crashed {
                world.crash(mode);
            }
            world.restart_all_solo().unwrap();
            world.check_all_answered_survived().unwrap();
            world.check_linearizable().unwrap();
        }
    }
}

#[test]
fn solo_op_with_other_threads_paused_mid_slot_meets_r4_and_r5() {
    let mut world = World::new(3, Fault::None, true);
    world.restart_all_solo().unwrap();
    let v0 = world.alloc_put_value(0);
    world.issue_op(0, ReqKind::Put(v0)).unwrap();
    world.finish_thread_solo(0).unwrap();

    let v1 = world.alloc_put_value(0);
    world.issue_op(1, ReqKind::Put(v1)).unwrap();
    while let Some(ref cmd) = world.threads[1].pending_cmd {
        let is_cas_slot = cmd.starts_with("cas 2 ");
        world.step_thread(1, false).unwrap();
        if is_cas_slot {
            break;
        }
    }

    let v2 = world.alloc_put_value(0);
    world.issue_op(2, ReqKind::Put(v2)).unwrap();
    world.finish_thread_solo(2).unwrap();
    world.issue_op(2, ReqKind::Take).unwrap();
    world.finish_thread_solo(2).unwrap();

    world.finish_all_solo().unwrap();
    world.check_all_answered_survived().unwrap();
    world.check_linearizable().unwrap();
}

#[test]
fn crash_allows_other_thread_to_work_before_interrupted_thread_restarts() {
    let mut world = World::new(2, Fault::None, true);
    world.restart_all_solo().unwrap();
    let v0 = world.alloc_put_value(0);
    world.issue_op(0, ReqKind::Put(v0)).unwrap();
    while let Some(ref cmd) = world.threads[0].pending_cmd {
        let is_cas_slot = cmd.starts_with("cas 1 ");
        world.step_thread(0, false).unwrap();
        if is_cas_slot {
            break;
        }
    }
    world.crash(CrashMode::AllLatest);
    world.start_thread(1).unwrap();
    world.finish_thread_solo(1).unwrap();
    world.issue_op(1, ReqKind::Take).unwrap();
    world.finish_thread_solo(1).unwrap();
    assert_eq!(world.threads[1].confirmed_r, v0);

    world.crash(CrashMode::AllSaved);
    world.restart_all_solo().unwrap();
    assert_eq!(world.threads[0].confirmed_k, 1);
    assert_eq!(world.threads[0].confirmed_r, 0);
    assert_eq!(world.threads[1].confirmed_k, 1);
    assert_eq!(world.threads[1].confirmed_r, v0);
    world.check_all_answered_survived().unwrap();
    world.check_linearizable().unwrap();
}

#[test]
fn check_r1_catches_lifo_bug() {
    let actions = [
        SchedAction::Start { tid: 0 },
        SchedAction::SoloFinish { tid: 0 },
        SchedAction::Put { tid: 0, hint: 1 },
        SchedAction::SoloFinish { tid: 0 },
        SchedAction::Put { tid: 0, hint: 2 },
        SchedAction::SoloFinish { tid: 0 },
        SchedAction::Take { tid: 0 },
        SchedAction::SoloFinish { tid: 0 },
    ];
    let res = run_schedule(1, &actions, Fault::FlipTakeToLifo, true);
    assert_eq!(res.unwrap_err().rule, RuleViolation::R1);
}

#[test]
fn check_r2_catches_dropped_save_bug() {
    let actions = [
        SchedAction::Start { tid: 0 },
        SchedAction::SoloFinish { tid: 0 },
        SchedAction::Put { tid: 0, hint: 1 },
        SchedAction::SoloFinish { tid: 0 },
        SchedAction::Crash {
            mode: CrashMode::AllSaved,
        },
        SchedAction::Start { tid: 0 },
        SchedAction::SoloFinish { tid: 0 },
    ];
    let res = run_schedule(1, &actions, Fault::DropLogSave, true);
    assert_eq!(res.unwrap_err().rule, RuleViolation::R2);
}

#[test]
fn check_r3_catches_dishonest_ready_bug() {
    let actions = [
        SchedAction::Start { tid: 0 },
        SchedAction::SoloFinish { tid: 0 },
        SchedAction::Put { tid: 0, hint: 1 },
        SchedAction::SoloFinish { tid: 0 },
        SchedAction::Crash {
            mode: CrashMode::AllSaved,
        },
        SchedAction::Start { tid: 0 },
        SchedAction::SoloFinish { tid: 0 },
    ];
    let res = run_schedule(1, &actions, Fault::WrongReadyCount, true);
    assert_eq!(res.unwrap_err().rule, RuleViolation::R3);
}

#[test]
fn check_r4_catches_blocking_loop_bug() {
    let actions = [
        SchedAction::Start { tid: 0 },
        SchedAction::SoloFinish { tid: 0 },
    ];
    let res = run_schedule(1, &actions, Fault::HangLoadLoop, true);
    assert_eq!(res.unwrap_err().rule, RuleViolation::R4);
}

#[test]
fn check_r5_catches_excess_saves_bug() {
    let actions = [
        SchedAction::Start { tid: 0 },
        SchedAction::SoloFinish { tid: 0 },
        SchedAction::Put { tid: 0, hint: 1 },
        SchedAction::SoloFinish { tid: 0 },
    ];
    let res = run_schedule(1, &actions, Fault::ExtraSaves, true);
    assert_eq!(res.unwrap_err().rule, RuleViolation::R5);
}
