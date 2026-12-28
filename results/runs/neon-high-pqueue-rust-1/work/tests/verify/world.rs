use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fmt::Debug;
use std::hash::Hash;

pub const MEM_WORDS: u16 = 1024;
pub const MAX_OPS_PER_THREAD: usize = 40;
pub const R4_STEP_LIMIT: usize = 3000;
pub const R5_SAVE_LIMIT: usize = 10;

pub trait Driver: Clone + Debug + Eq + Hash {
    fn new() -> Self;
    fn answer(&mut self, line: &str) -> String;
}

impl Driver for solution::Machine {
    fn new() -> Self {
        Self::new()
    }

    fn answer(&mut self, line: &str) -> String {
        Self::answer(self, line)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuleViolation {
    R1NotLinearizable(String),
    R2LostEffect(String),
    R3DishonestRestart(String),
    R4Blocked(String),
    R5TooManySaves(String),
    ProtocolError(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct WordState {
    current: u32,
    choices: Vec<u32>,
}

impl WordState {
    fn new() -> Self {
        Self {
            current: 0,
            choices: vec![0],
        }
    }

    fn write(&mut self, val: u32) {
        self.current = val;
        if !self.choices.contains(&val) {
            self.choices.push(val);
        }
    }

    fn save(&mut self) {
        self.choices.clear();
        self.choices.push(self.current);
    }

    fn is_zero_clean(&self) -> bool {
        self.current == 0 && self.choices.len() == 1 && self.choices[0] == 0
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct PersistentMemory {
    words: BTreeMap<u16, WordState>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemExecResult {
    pub reply: String,
    pub was_save: bool,
}

impl PersistentMemory {
    pub fn new() -> Self {
        Self::default()
    }

    fn parse_word(tok: Option<&str>) -> Result<u16, RuleViolation> {
        let s = tok.ok_or_else(|| RuleViolation::ProtocolError("missing word index".to_owned()))?;
        let w = s
            .parse::<u16>()
            .map_err(|_| RuleViolation::ProtocolError(format!("bad word index: {s}")))?;
        if w >= MEM_WORDS {
            return Err(RuleViolation::ProtocolError(format!(
                "word index out of range: {w}"
            )));
        }
        Ok(w)
    }

    fn parse_u32(tok: Option<&str>) -> Result<u32, RuleViolation> {
        let s = tok.ok_or_else(|| RuleViolation::ProtocolError("missing u32".to_owned()))?;
        s.parse::<u32>()
            .map_err(|_| RuleViolation::ProtocolError(format!("bad u32: {s}")))
    }

    pub fn execute(&mut self, line: &str) -> Result<MemExecResult, RuleViolation> {
        let mut parts = line.split_ascii_whitespace();
        let cmd = parts
            .next()
            .ok_or_else(|| RuleViolation::ProtocolError("empty memory op".to_owned()))?;
        let res = match cmd {
            "load" => {
                let w = Self::parse_word(parts.next())?;
                if parts.next().is_some() {
                    return Err(RuleViolation::ProtocolError(format!(
                        "extra tokens in load: {line}"
                    )));
                }
                let val = self.words.get(&w).map_or(0, |ws| ws.current);
                MemExecResult {
                    reply: val.to_string(),
                    was_save: false,
                }
            }
            "store" => {
                let w = Self::parse_word(parts.next())?;
                let v = Self::parse_u32(parts.next())?;
                if parts.next().is_some() {
                    return Err(RuleViolation::ProtocolError(format!(
                        "extra tokens in store: {line}"
                    )));
                }
                self.words.entry(w).or_insert_with(WordState::new).write(v);
                MemExecResult {
                    reply: "ok".to_owned(),
                    was_save: false,
                }
            }
            "cas" => {
                let w = Self::parse_word(parts.next())?;
                let old = Self::parse_u32(parts.next())?;
                let new_val = Self::parse_u32(parts.next())?;
                if parts.next().is_some() {
                    return Err(RuleViolation::ProtocolError(format!(
                        "extra tokens in cas: {line}"
                    )));
                }
                let seen = self.words.get(&w).map_or(0, |ws| ws.current);
                if seen == old {
                    self.words
                        .entry(w)
                        .or_insert_with(WordState::new)
                        .write(new_val);
                }
                MemExecResult {
                    reply: seen.to_string(),
                    was_save: false,
                }
            }
            "add" => {
                let w = Self::parse_word(parts.next())?;
                let d = Self::parse_u32(parts.next())?;
                if parts.next().is_some() {
                    return Err(RuleViolation::ProtocolError(format!(
                        "extra tokens in add: {line}"
                    )));
                }
                let entry = self.words.entry(w).or_insert_with(WordState::new);
                let seen = entry.current;
                entry.write(seen.wrapping_add(d));
                MemExecResult {
                    reply: seen.to_string(),
                    was_save: false,
                }
            }
            "save" => {
                let w = Self::parse_word(parts.next())?;
                if parts.next().is_some() {
                    return Err(RuleViolation::ProtocolError(format!(
                        "extra tokens in save: {line}"
                    )));
                }
                if let Some(ws) = self.words.get_mut(&w) {
                    ws.save();
                    if ws.is_zero_clean() {
                        self.words.remove(&w);
                    }
                }
                MemExecResult {
                    reply: "ok".to_owned(),
                    was_save: true,
                }
            }
            _ => {
                return Err(RuleViolation::ProtocolError(format!(
                    "unknown memory op: {line}"
                )));
            }
        };
        Ok(res)
    }

    pub fn crash_with_selectors(&mut self, selectors: &[usize]) {
        let mut next = BTreeMap::new();
        let mut sel_idx = 0usize;
        for (&w, ws) in &self.words {
            let chosen = if ws.choices.len() <= 1 {
                ws.choices[0]
            } else {
                let pick = selectors.get(sel_idx).copied().unwrap_or(0);
                sel_idx += 1;
                ws.choices[pick % ws.choices.len()]
            };
            if chosen != 0 {
                next.insert(
                    w,
                    WordState {
                        current: chosen,
                        choices: vec![chosen],
                    },
                );
            }
        }
        self.words = next;
    }

    pub fn crash_revert_all_unsaved(&mut self) {
        let mut next = BTreeMap::new();
        for (&w, ws) in &self.words {
            let chosen = ws.choices[0];
            if chosen != 0 {
                next.insert(
                    w,
                    WordState {
                        current: chosen,
                        choices: vec![chosen],
                    },
                );
            }
        }
        self.words = next;
    }

    pub fn all_crash_outcomes(&self) -> Vec<Self> {
        let mut outcomes = vec![Self::new()];
        for (&w, ws) in &self.words {
            let mut expanded = Vec::with_capacity(outcomes.len() * ws.choices.len());
            for base in &outcomes {
                for &choice in &ws.choices {
                    let mut cloned = base.clone();
                    if choice != 0 {
                        cloned.words.insert(
                            w,
                            WordState {
                                current: choice,
                                choices: vec![choice],
                            },
                        );
                    }
                    expanded.push(cloned);
                }
            }
            outcomes = expanded;
        }
        outcomes
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReqKind {
    Put(u32),
    Take,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OpOutcome {
    Committed { resp: usize, ret: u32 },
    DefinitivelyNotTaken,
    Unresolved,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OpRecord {
    pub kind: ReqKind,
    pub invoke: usize,
    pub outcome: OpOutcome,
    pub answered_directly: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ThreadPhase {
    Dead,
    InStart {
        pending_op: String,
        steps: usize,
    },
    Idle,
    InRequest {
        op_idx: usize,
        kind: ReqKind,
        pending_op: String,
        steps: usize,
        saves: usize,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ThreadSlot<D: Driver> {
    pub machine: Option<D>,
    pub phase: ThreadPhase,
    pub requests_sent: usize,
    pub committed_count: usize,
    pub last_committed_result: u32,
    pub unconfirmed_op_idx: Option<usize>,
    pub ops: Vec<OpRecord>,
}

impl<D: Driver> ThreadSlot<D> {
    fn new() -> Self {
        Self {
            machine: None,
            phase: ThreadPhase::Dead,
            requests_sent: 0,
            committed_count: 0,
            last_committed_result: 0,
            unconfirmed_op_idx: None,
            ops: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct World<D: Driver> {
    pub num_threads: usize,
    pub id_base: usize,
    pub mem: PersistentMemory,
    pub threads: Vec<ThreadSlot<D>>,
    pub clock: usize,
}

enum ParsedOutput {
    MemOp(String),
    Ready(usize, u32),
    DonePut,
    DoneTake(u32),
}

fn parse_output(out: &str) -> Result<ParsedOutput, RuleViolation> {
    let mut parts = out.split_ascii_whitespace();
    let head = parts
        .next()
        .ok_or_else(|| RuleViolation::ProtocolError("empty output".to_owned()))?;
    match head {
        "load" | "store" | "cas" | "add" | "save" => Ok(ParsedOutput::MemOp(out.to_owned())),
        "ready" => {
            let k_s = parts
                .next()
                .ok_or_else(|| RuleViolation::ProtocolError(format!("bad ready: {out}")))?;
            let r_s = parts
                .next()
                .ok_or_else(|| RuleViolation::ProtocolError(format!("bad ready: {out}")))?;
            if parts.next().is_some() {
                return Err(RuleViolation::ProtocolError(format!("bad ready: {out}")));
            }
            let k = k_s
                .parse::<usize>()
                .map_err(|_| RuleViolation::ProtocolError(format!("bad ready k: {out}")))?;
            let r = r_s
                .parse::<u32>()
                .map_err(|_| RuleViolation::ProtocolError(format!("bad ready r: {out}")))?;
            Ok(ParsedOutput::Ready(k, r))
        }
        "done" => {
            if let Some(v_s) = parts.next() {
                if parts.next().is_some() {
                    return Err(RuleViolation::ProtocolError(format!("bad done: {out}")));
                }
                let v = v_s
                    .parse::<u32>()
                    .map_err(|_| RuleViolation::ProtocolError(format!("bad done v: {out}")))?;
                Ok(ParsedOutput::DoneTake(v))
            } else {
                Ok(ParsedOutput::DonePut)
            }
        }
        _ => Err(RuleViolation::ProtocolError(format!(
            "unexpected output: {out}"
        ))),
    }
}

impl<D: Driver> World<D> {
    pub fn new(num_threads: usize) -> Self {
        Self::with_id_base(num_threads, 0)
    }

    pub fn with_id_base(num_threads: usize, id_base: usize) -> Self {
        assert!((1..=4).contains(&num_threads));
        let threads = (0..num_threads).map(|_| ThreadSlot::new()).collect();
        Self {
            num_threads,
            id_base,
            mem: PersistentMemory::new(),
            threads,
            clock: 0,
        }
    }

    fn tick(&mut self) -> usize {
        self.clock += 1;
        self.clock
    }

    pub fn start_thread(&mut self, tid: usize) -> Result<(), RuleViolation> {
        if !matches!(self.threads[tid].phase, ThreadPhase::Dead) {
            return Ok(());
        }
        let mut machine = D::new();
        let start_cmd = format!("start {} {}", tid + self.id_base, self.num_threads);
        let out = machine.answer(&start_cmd);
        let parsed = parse_output(&out)?;
        match parsed {
            ParsedOutput::MemOp(op) => {
                self.threads[tid].machine = Some(machine);
                self.threads[tid].phase = ThreadPhase::InStart {
                    pending_op: op,
                    steps: 0,
                };
                Ok(())
            }
            ParsedOutput::Ready(k, r) => {
                self.threads[tid].machine = Some(machine);
                self.finish_start(tid, k, r)
            }
            ParsedOutput::DonePut | ParsedOutput::DoneTake(_) => Err(RuleViolation::ProtocolError(
                format!("unexpected done during start: {out}"),
            )),
        }
    }

    fn finish_start(&mut self, tid: usize, k: usize, r: u32) -> Result<(), RuleViolation> {
        let now = self.tick();
        let slot = &mut self.threads[tid];
        slot.phase = ThreadPhase::Idle;
        if let Some(op_idx) = slot.unconfirmed_op_idx {
            if k < slot.committed_count {
                return Err(RuleViolation::R2LostEffect(format!(
                    "thread {tid} ready k={k} < committed_count={}",
                    slot.committed_count
                )));
            }
            if k == slot.committed_count {
                if r != slot.last_committed_result {
                    return Err(RuleViolation::R3DishonestRestart(format!(
                        "thread {tid} ready r={r} != last_committed_result={} when k unchanged ({k})",
                        slot.last_committed_result
                    )));
                }
                slot.ops[op_idx].outcome = OpOutcome::DefinitivelyNotTaken;
                slot.unconfirmed_op_idx = None;
                Ok(())
            } else if k == slot.committed_count + 1 {
                if matches!(slot.ops[op_idx].kind, ReqKind::Put(_)) && r != 0 {
                    return Err(RuleViolation::R3DishonestRestart(format!(
                        "thread {tid} ready r={r} != 0 for interrupted put"
                    )));
                }
                slot.ops[op_idx].outcome = OpOutcome::Committed { resp: now, ret: r };
                slot.committed_count = k;
                slot.last_committed_result = r;
                slot.unconfirmed_op_idx = None;
                Ok(())
            } else {
                Err(RuleViolation::R3DishonestRestart(format!(
                    "thread {tid} ready k={k} jumped past committed_count={} + 1",
                    slot.committed_count
                )))
            }
        } else {
            if k < slot.committed_count {
                return Err(RuleViolation::R2LostEffect(format!(
                    "thread {tid} ready k={k} < committed_count={} with no interrupted op",
                    slot.committed_count
                )));
            }
            if k != slot.committed_count || r != slot.last_committed_result {
                return Err(RuleViolation::R3DishonestRestart(format!(
                    "thread {tid} ready ({k}, {r}) != expected ({}, {}) with no interrupted op",
                    slot.committed_count, slot.last_committed_result
                )));
            }
            Ok(())
        }
    }

    pub fn issue_request(&mut self, tid: usize, kind: ReqKind) -> Result<(), RuleViolation> {
        if !matches!(self.threads[tid].phase, ThreadPhase::Idle) {
            return Ok(());
        }
        if self.threads[tid].requests_sent >= MAX_OPS_PER_THREAD {
            return Ok(());
        }
        let invoke = self.tick();
        let req_str = match kind {
            ReqKind::Put(v) => {
                assert!((1..=1_000_000).contains(&v));
                format!("put {v}")
            }
            ReqKind::Take => "take".to_owned(),
        };
        let slot = &mut self.threads[tid];
        let op_idx = slot.ops.len();
        slot.ops.push(OpRecord {
            kind,
            invoke,
            outcome: OpOutcome::Unresolved,
            answered_directly: false,
        });
        slot.requests_sent += 1;
        let out = slot.machine.as_mut().unwrap().answer(&req_str);
        let parsed = parse_output(&out)?;
        match parsed {
            ParsedOutput::MemOp(op) => {
                slot.phase = ThreadPhase::InRequest {
                    op_idx,
                    kind,
                    pending_op: op,
                    steps: 0,
                    saves: 0,
                };
                Ok(())
            }
            ParsedOutput::DonePut => match kind {
                ReqKind::Put(_) => {
                    self.finish_request(tid, op_idx, 0);
                    Ok(())
                }
                ReqKind::Take => Err(RuleViolation::ProtocolError(
                    "got done without value for take".to_owned(),
                )),
            },
            ParsedOutput::DoneTake(v) => match kind {
                ReqKind::Take => {
                    self.finish_request(tid, op_idx, v);
                    Ok(())
                }
                ReqKind::Put(_) => Err(RuleViolation::ProtocolError(format!(
                    "got done {v} for put"
                ))),
            },
            ParsedOutput::Ready(_, _) => Err(RuleViolation::ProtocolError(format!(
                "unexpected ready during request: {out}"
            ))),
        }
    }

    fn finish_request(&mut self, tid: usize, op_idx: usize, ret: u32) {
        let now = self.tick();
        let slot = &mut self.threads[tid];
        slot.ops[op_idx].outcome = OpOutcome::Committed { resp: now, ret };
        slot.ops[op_idx].answered_directly = true;
        slot.committed_count += 1;
        slot.last_committed_result = ret;
        slot.phase = ThreadPhase::Idle;
    }

    pub fn step_thread(&mut self, tid: usize) -> Result<bool, RuleViolation> {
        let phase = self.threads[tid].phase.clone();
        match phase {
            ThreadPhase::Dead | ThreadPhase::Idle => Ok(false),
            ThreadPhase::InStart { pending_op, steps } => {
                let exec = self.mem.execute(&pending_op)?;
                let new_steps = steps + 1;
                let out = self.threads[tid]
                    .machine
                    .as_mut()
                    .unwrap()
                    .answer(&exec.reply);
                match parse_output(&out)? {
                    ParsedOutput::MemOp(next_op) => {
                        self.threads[tid].phase = ThreadPhase::InStart {
                            pending_op: next_op,
                            steps: new_steps,
                        };
                        Ok(true)
                    }
                    ParsedOutput::Ready(k, r) => {
                        self.finish_start(tid, k, r)?;
                        Ok(true)
                    }
                    ParsedOutput::DonePut | ParsedOutput::DoneTake(_) => {
                        Err(RuleViolation::ProtocolError(format!(
                            "unexpected done during start: {out}"
                        )))
                    }
                }
            }
            ThreadPhase::InRequest {
                op_idx,
                kind,
                pending_op,
                steps,
                saves,
            } => {
                let exec = self.mem.execute(&pending_op)?;
                let new_steps = steps + 1;
                let new_saves = saves + usize::from(exec.was_save);
                let out = self.threads[tid]
                    .machine
                    .as_mut()
                    .unwrap()
                    .answer(&exec.reply);
                match parse_output(&out)? {
                    ParsedOutput::MemOp(next_op) => {
                        self.threads[tid].phase = ThreadPhase::InRequest {
                            op_idx,
                            kind,
                            pending_op: next_op,
                            steps: new_steps,
                            saves: new_saves,
                        };
                        Ok(true)
                    }
                    ParsedOutput::DonePut => match kind {
                        ReqKind::Put(_) => {
                            self.finish_request(tid, op_idx, 0);
                            Ok(true)
                        }
                        ReqKind::Take => Err(RuleViolation::ProtocolError(
                            "done without value for take".to_owned(),
                        )),
                    },
                    ParsedOutput::DoneTake(v) => match kind {
                        ReqKind::Take => {
                            self.finish_request(tid, op_idx, v);
                            Ok(true)
                        }
                        ReqKind::Put(_) => {
                            Err(RuleViolation::ProtocolError(format!("done {v} for put")))
                        }
                    },
                    ParsedOutput::Ready(_, _) => Err(RuleViolation::ProtocolError(format!(
                        "unexpected ready during request: {out}"
                    ))),
                }
            }
        }
    }

    pub fn power_loss_with_selectors(&mut self, selectors: &[usize]) {
        self.mem.crash_with_selectors(selectors);
        self.kill_all_threads();
    }

    pub fn power_loss_revert_all_unsaved(&mut self) {
        self.mem.crash_revert_all_unsaved();
        self.kill_all_threads();
    }

    pub fn power_loss_all_outcomes(&self) -> Vec<Self> {
        let mut killed = self.clone();
        killed.kill_all_threads();
        self.mem
            .all_crash_outcomes()
            .into_iter()
            .map(|mem| {
                let mut w = killed.clone();
                w.mem = mem;
                w
            })
            .collect()
    }

    fn kill_all_threads(&mut self) {
        for slot in &mut self.threads {
            if let ThreadPhase::InRequest { op_idx, .. } = slot.phase {
                slot.unconfirmed_op_idx = Some(op_idx);
            }
            slot.machine = None;
            slot.phase = ThreadPhase::Dead;
        }
    }

    pub fn run_solo_until_idle(
        &mut self,
        tid: usize,
        check_r5: bool,
    ) -> Result<(usize, usize), RuleViolation> {
        let is_request = matches!(self.threads[tid].phase, ThreadPhase::InRequest { .. });
        let mut solo_steps = 0usize;
        let mut solo_saves = 0usize;
        loop {
            match &self.threads[tid].phase {
                ThreadPhase::Dead | ThreadPhase::Idle => break,
                ThreadPhase::InStart { pending_op, .. } => {
                    if solo_steps >= R4_STEP_LIMIT {
                        return Err(RuleViolation::R4Blocked(format!(
                            "thread {tid} exceeded {R4_STEP_LIMIT} steps during start"
                        )));
                    }
                    let was_save = pending_op.starts_with("save ");
                    self.step_thread(tid)?;
                    solo_steps += 1;
                    if was_save {
                        solo_saves += 1;
                    }
                }
                ThreadPhase::InRequest { pending_op, .. } => {
                    if solo_steps >= R4_STEP_LIMIT {
                        return Err(RuleViolation::R4Blocked(format!(
                            "thread {tid} exceeded {R4_STEP_LIMIT} steps during request"
                        )));
                    }
                    let was_save = pending_op.starts_with("save ");
                    self.step_thread(tid)?;
                    solo_steps += 1;
                    if was_save {
                        solo_saves += 1;
                    }
                }
            }
        }
        if check_r5 && is_request && solo_saves > R5_SAVE_LIMIT {
            return Err(RuleViolation::R5TooManySaves(format!(
                "thread {tid} used {solo_saves} saves > {R5_SAVE_LIMIT} solo"
            )));
        }
        Ok((solo_steps, solo_saves))
    }

    pub fn check_r1_linearizable(&self) -> Result<(), RuleViolation> {
        let mut per_thread: [Vec<OpRecord>; 4] = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
        for (t, slot) in self.threads.iter().enumerate() {
            for &rec in &slot.ops {
                if !matches!(rec.outcome, OpOutcome::DefinitivelyNotTaken) {
                    per_thread[t].push(rec);
                }
            }
        }
        if is_linearizable(&per_thread) {
            Ok(())
        } else {
            Err(RuleViolation::R1NotLinearizable(format!(
                "history not linearizable: {per_thread:?}"
            )))
        }
    }

    pub fn check_r2_durability_after_crash(&self) -> Result<(), RuleViolation> {
        let mut probe = self.clone();
        probe.power_loss_revert_all_unsaved();
        for tid in 0..probe.num_threads {
            probe.start_thread(tid)?;
            probe.run_solo_until_idle(tid, false)?;
        }
        for tid in 0..probe.num_threads {
            while probe.threads[tid].requests_sent < MAX_OPS_PER_THREAD {
                probe.issue_request(tid, ReqKind::Take)?;
                probe.run_solo_until_idle(tid, false)?;
                if probe.threads[tid].last_committed_result == 0 {
                    break;
                }
            }
        }
        probe.check_r1_linearizable().map_err(|err| match err {
            RuleViolation::R1NotLinearizable(msg) => {
                RuleViolation::R2LostEffect(format!("post-crash history broken: {msg}"))
            }
            other @ (RuleViolation::R2LostEffect(_)
            | RuleViolation::R3DishonestRestart(_)
            | RuleViolation::R4Blocked(_)
            | RuleViolation::R5TooManySaves(_)
            | RuleViolation::ProtocolError(_)) => other,
        })?;
        Ok(())
    }

    pub fn check_r3_double_crash_idempotent(&self) -> Result<(), RuleViolation> {
        let mut probe = self.clone();
        probe.power_loss_revert_all_unsaved();
        let mut first_ready = Vec::with_capacity(probe.num_threads);
        for tid in 0..probe.num_threads {
            probe.start_thread(tid)?;
            probe.run_solo_until_idle(tid, false)?;
            first_ready.push((
                probe.threads[tid].committed_count,
                probe.threads[tid].last_committed_result,
            ));
        }
        probe.check_r1_linearizable().map_err(|err| match err {
            RuleViolation::R1NotLinearizable(msg) => {
                RuleViolation::R3DishonestRestart(format!("first ready inconsistent: {msg}"))
            }
            other @ (RuleViolation::R2LostEffect(_)
            | RuleViolation::R3DishonestRestart(_)
            | RuleViolation::R4Blocked(_)
            | RuleViolation::R5TooManySaves(_)
            | RuleViolation::ProtocolError(_)) => other,
        })?;
        probe.power_loss_revert_all_unsaved();
        for tid in 0..probe.num_threads {
            probe.start_thread(tid)?;
            probe.run_solo_until_idle(tid, false)?;
            let second = (
                probe.threads[tid].committed_count,
                probe.threads[tid].last_committed_result,
            );
            if second != first_ready[tid] {
                return Err(RuleViolation::R3DishonestRestart(format!(
                    "thread {tid} second ready {second:?} != first ready {:?}",
                    first_ready[tid]
                )));
            }
        }
        Ok(())
    }
}

fn is_linearizable(per_thread: &[Vec<OpRecord>; 4]) -> bool {
    let mut visited: HashSet<([usize; 4], Vec<u32>)> = HashSet::new();
    let mut queue = VecDeque::new();
    dfs_linearize(per_thread, [0, 0, 0, 0], &mut queue, &mut visited)
}

fn dfs_linearize(
    per_thread: &[Vec<OpRecord>; 4],
    pos: [usize; 4],
    queue: &mut VecDeque<u32>,
    visited: &mut HashSet<([usize; 4], Vec<u32>)>,
) -> bool {
    let mut min_resp = usize::MAX;
    for t in 0..4 {
        if pos[t] < per_thread[t].len()
            && let OpOutcome::Committed { resp, .. } = per_thread[t][pos[t]].outcome
            && resp < min_resp
        {
            min_resp = resp;
        }
    }
    if min_resp == usize::MAX {
        return true;
    }

    let key = (pos, queue.iter().copied().collect::<Vec<u32>>());
    if !visited.insert(key) {
        return false;
    }

    for t in 0..4 {
        if pos[t] >= per_thread[t].len() {
            continue;
        }
        let op = per_thread[t][pos[t]];
        if op.invoke >= min_resp {
            continue;
        }
        let mut next_pos = pos;
        next_pos[t] += 1;
        match op.kind {
            ReqKind::Put(v) => {
                queue.push_back(v);
                if dfs_linearize(per_thread, next_pos, queue, visited) {
                    return true;
                }
                queue.pop_back();
            }
            ReqKind::Take => match op.outcome {
                OpOutcome::Committed { ret, .. } => {
                    if ret == 0 {
                        if queue.is_empty() && dfs_linearize(per_thread, next_pos, queue, visited) {
                            return true;
                        }
                    } else if queue.front().copied() == Some(ret) {
                        let popped = queue.pop_front().unwrap();
                        if dfs_linearize(per_thread, next_pos, queue, visited) {
                            return true;
                        }
                        queue.push_front(popped);
                    }
                }
                OpOutcome::Unresolved => {
                    let popped = queue.pop_front();
                    if dfs_linearize(per_thread, next_pos, queue, visited) {
                        return true;
                    }
                    if let Some(val) = popped {
                        queue.push_front(val);
                    }
                }
                OpOutcome::DefinitivelyNotTaken => {}
            },
        }
    }
    false
}
