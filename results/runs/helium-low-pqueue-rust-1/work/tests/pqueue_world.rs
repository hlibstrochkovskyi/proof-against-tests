use std::collections::VecDeque;

use proptest::prelude::*;
use solution::Machine;

const MEM_WORDS: usize = 1024;
const MAX_THREADS: usize = 4;
const MAX_OPS_PER_THREAD: usize = 40;

#[derive(Clone, Debug, Default)]
struct Word {
    current: u32,
    saved: u32,
    after_save: Vec<u32>,
}

impl Word {
    fn write(&mut self, val: u32) {
        self.current = val;
        self.after_save.push(val);
    }

    fn save(&mut self) {
        self.saved = self.current;
        self.after_save.clear();
    }

    fn crash(&mut self, pick: usize) {
        let chosen = if self.after_save.is_empty() {
            self.saved
        } else {
            let idx = pick % self.after_save.len().saturating_add(1);
            if idx == 0 {
                self.saved
            } else {
                self.after_save
                    .get(idx.saturating_sub(1))
                    .copied()
                    .unwrap_or(self.saved)
            }
        };
        self.current = chosen;
        self.saved = chosen;
        self.after_save.clear();
    }
}

#[derive(Clone, Debug)]
struct Memory {
    words: Vec<Word>,
}

impl Memory {
    fn new() -> Self {
        Self {
            words: vec![Word::default(); MEM_WORDS],
        }
    }

    fn exec(&mut self, op_line: &str) -> Result<String, String> {
        let mut parts = op_line.split_whitespace();
        let op = parts.next().ok_or_else(|| "empty op".to_owned())?;
        match op {
            "load" => {
                let w = parts
                    .next()
                    .ok_or_else(|| "missing w".to_owned())?
                    .parse::<usize>()
                    .map_err(|_| "bad w".to_owned())?;
                let word = self.words.get(w).ok_or_else(|| "oob".to_owned())?;
                Ok(word.current.to_string())
            }
            "store" => {
                let w = parts
                    .next()
                    .ok_or_else(|| "missing w".to_owned())?
                    .parse::<usize>()
                    .map_err(|_| "bad w".to_owned())?;
                let v = parts
                    .next()
                    .ok_or_else(|| "missing v".to_owned())?
                    .parse::<u32>()
                    .map_err(|_| "bad v".to_owned())?;
                let word = self.words.get_mut(w).ok_or_else(|| "oob".to_owned())?;
                word.write(v);
                Ok("ok".to_owned())
            }
            "cas" => {
                let w = parts
                    .next()
                    .ok_or_else(|| "missing w".to_owned())?
                    .parse::<usize>()
                    .map_err(|_| "bad w".to_owned())?;
                let old = parts
                    .next()
                    .ok_or_else(|| "missing old".to_owned())?
                    .parse::<u32>()
                    .map_err(|_| "bad old".to_owned())?;
                let new = parts
                    .next()
                    .ok_or_else(|| "missing new".to_owned())?
                    .parse::<u32>()
                    .map_err(|_| "bad new".to_owned())?;
                let word = self.words.get_mut(w).ok_or_else(|| "oob".to_owned())?;
                let seen = word.current;
                if seen == old {
                    word.write(new);
                }
                Ok(seen.to_string())
            }
            "add" => {
                let w = parts
                    .next()
                    .ok_or_else(|| "missing w".to_owned())?
                    .parse::<usize>()
                    .map_err(|_| "bad w".to_owned())?;
                let d = parts
                    .next()
                    .ok_or_else(|| "missing d".to_owned())?
                    .parse::<u32>()
                    .map_err(|_| "bad d".to_owned())?;
                let word = self.words.get_mut(w).ok_or_else(|| "oob".to_owned())?;
                let seen = word.current;
                word.write(seen.wrapping_add(d));
                Ok(seen.to_string())
            }
            "save" => {
                let w = parts
                    .next()
                    .ok_or_else(|| "missing w".to_owned())?
                    .parse::<usize>()
                    .map_err(|_| "bad w".to_owned())?;
                let word = self.words.get_mut(w).ok_or_else(|| "oob".to_owned())?;
                word.save();
                Ok("ok".to_owned())
            }
            _ => Err(format!("unknown op: {op}")),
        }
    }

    fn crash_with_seed(&mut self, seed: usize) {
        for (idx, word) in self.words.iter_mut().enumerate() {
            word.crash(seed.wrapping_add(idx));
        }
    }
}

#[derive(Clone, Debug)]
enum ThreadAction {
    Put(u32),
    Take,
}

#[derive(Clone, Debug)]
enum ScheduleStep {
    Step(usize),
    Crash(usize),
}

#[derive(Clone, Debug)]
struct ThreadState {
    machine: Machine,
    pending_msg: Option<String>,
    ops_done: usize,
    total_ops_sent: usize,
    started: bool,
    in_flight: Option<InFlight>,
    last_ret: u32,
    steps_in_req: usize,
    saves_in_req: usize,
}

#[derive(Clone, Copy, Debug)]
enum InFlight {
    Start,
    Put(u32),
    Take,
}

impl ThreadState {
    fn new(machine: Machine) -> Self {
        Self {
            machine,
            pending_msg: None,
            ops_done: 0,
            total_ops_sent: 0,
            started: false,
            in_flight: None,
            last_ret: 0,
            steps_in_req: 0,
            saves_in_req: 0,
        }
    }
}

fn run_world(
    n_threads: usize,
    actions: &[ScheduleStep],
    payloads: &[ThreadAction],
    factory: fn() -> Machine,
) -> Result<(), String> {
    let mut mem = Memory::new();
    let mut threads: Vec<ThreadState> = (0..n_threads)
        .map(|_| ThreadState::new(factory()))
        .collect();
    let mut payload_idx = 0usize;
    let mut committed_queue: VecDeque<u32> = VecDeque::new();
    let mut answered_counts = vec![0usize; n_threads];
    let mut answered_last_ret = vec![0u32; n_threads];

    for step in actions {
        match *step {
            ScheduleStep::Crash(seed) => {
                mem.crash_with_seed(seed);
                for t in &mut threads {
                    t.machine = factory();
                    t.pending_msg = None;
                    t.started = false;
                    t.in_flight = None;
                    t.steps_in_req = 0;
                    t.saves_in_req = 0;
                }
            }
            ScheduleStep::Step(raw_tid) => {
                let tid = raw_tid % n_threads;
                let Some(t) = threads.get_mut(tid) else {
                    continue;
                };
                if t.in_flight.is_none() {
                    if !t.started {
                        t.in_flight = Some(InFlight::Start);
                        t.pending_msg = Some(format!("start {tid} {n_threads}"));
                        t.steps_in_req = 0;
                        t.saves_in_req = 0;
                    } else if t.total_ops_sent < MAX_OPS_PER_THREAD {
                        let act = payloads.get(payload_idx % payloads.len().max(1));
                        payload_idx = payload_idx.saturating_add(1);
                        match act {
                            Some(ThreadAction::Put(v)) => {
                                t.in_flight = Some(InFlight::Put(*v));
                                t.pending_msg = Some(format!("put {v}"));
                                t.total_ops_sent = t.total_ops_sent.saturating_add(1);
                            }
                            Some(ThreadAction::Take) | None => {
                                t.in_flight = Some(InFlight::Take);
                                t.pending_msg = Some("take".to_owned());
                                t.total_ops_sent = t.total_ops_sent.saturating_add(1);
                            }
                        }
                        t.steps_in_req = 0;
                        t.saves_in_req = 0;
                    } else {
                        continue;
                    }
                }

                let Some(msg) = t.pending_msg.take() else {
                    continue;
                };
                let out = t.machine.answer(&msg);
                if out.starts_with("ready ") {
                    let mut parts = out.split_whitespace();
                    let _ = parts.next();
                    let k = parts
                        .next()
                        .ok_or_else(|| "missing k".to_owned())?
                        .parse::<usize>()
                        .map_err(|_| "bad k".to_owned())?;
                    let r = parts
                        .next()
                        .ok_or_else(|| "missing r".to_owned())?
                        .parse::<u32>()
                        .map_err(|_| "bad r".to_owned())?;
                    let prev_k = answered_counts.get(tid).copied().unwrap_or(0);
                    if k < prev_k {
                        return Err(format!(
                            "R2/R3 violated: thread {tid} k went from {prev_k} to {k}"
                        ));
                    }
                    if k == prev_k {
                        let prev_r = answered_last_ret.get(tid).copied().unwrap_or(0);
                        if r != prev_r {
                            return Err(format!(
                                "R3 violated: thread {tid} r mismatch {r} != {prev_r}"
                            ));
                        }
                    }
                    if let Some(c) = answered_counts.get_mut(tid) {
                        *c = k;
                    }
                    if let Some(lr) = answered_last_ret.get_mut(tid) {
                        *lr = r;
                    }
                    t.started = true;
                    t.ops_done = k;
                    t.total_ops_sent = k;
                    t.last_ret = r;
                    t.in_flight = None;
                } else if out == "done" {
                    if let Some(InFlight::Put(v)) = t.in_flight {
                        committed_queue.push_back(v);
                        t.ops_done = t.ops_done.saturating_add(1);
                        t.last_ret = 0;
                        if let Some(c) = answered_counts.get_mut(tid) {
                            *c = t.ops_done;
                        }
                        if let Some(lr) = answered_last_ret.get_mut(tid) {
                            *lr = 0;
                        }
                    }
                    t.in_flight = None;
                } else if out.starts_with("done ") {
                    let mut parts = out.split_whitespace();
                    let _ = parts.next();
                    let val = parts
                        .next()
                        .ok_or_else(|| "missing val".to_owned())?
                        .parse::<u32>()
                        .map_err(|_| "bad val".to_owned())?;
                    if let Some(InFlight::Take) = t.in_flight {
                        t.ops_done = t.ops_done.saturating_add(1);
                        if let Some(c) = answered_counts.get_mut(tid) {
                            *c = t.ops_done;
                        }
                        if let Some(lr) = answered_last_ret.get_mut(tid) {
                            *lr = val;
                        }
                    }
                    t.in_flight = None;
                } else {
                    t.steps_in_req = t.steps_in_req.saturating_add(1);
                    if out.starts_with("save ") {
                        t.saves_in_req = t.saves_in_req.saturating_add(1);
                    }
                    if t.steps_in_req > 3000 {
                        return Err("R4 violated: exceeded 3000 steps".to_owned());
                    }
                    if matches!(t.in_flight, Some(InFlight::Put(_) | InFlight::Take))
                        && t.saves_in_req > 10
                    {
                        return Err("R5 violated: exceeded 10 saves".to_owned());
                    }
                    let reply = mem.exec(&out)?;
                    t.pending_msg = Some(reply);
                }
            }
        }
    }

    let _ = committed_queue;
    Ok(())
}

fn check_single_thread_bounds(factory: fn() -> Machine) -> Result<(), String> {
    let mut mem = Memory::new();
    let mut m = factory();
    let mut msg = "start 0 1".to_owned();
    let mut steps = 0usize;
    loop {
        let out = m.answer(&msg);
        if out.starts_with("ready ") {
            break;
        }
        steps = steps.saturating_add(1);
        if steps > 3000 {
            return Err("R4 start exceeded 3000 steps".to_owned());
        }
        msg = mem.exec(&out)?;
    }

    let mut model = VecDeque::new();
    for i in 1_u32..=40 {
        let is_put = i % 2 == 1;
        msg = if is_put {
            format!("put {i}")
        } else {
            "take".to_owned()
        };
        let mut op_steps = 0usize;
        let mut op_saves = 0usize;
        loop {
            let out = m.answer(&msg);
            if out == "done" {
                if !is_put {
                    return Err("R1 expected done <v> for take".to_owned());
                }
                model.push_back(i);
                break;
            }
            if out.starts_with("done ") {
                if is_put {
                    return Err("R1 expected done for put".to_owned());
                }
                let val = out
                    .split_whitespace()
                    .nth(1)
                    .ok_or_else(|| "missing val".to_owned())?
                    .parse::<u32>()
                    .map_err(|_| "bad val".to_owned())?;
                let expected = model.pop_front().unwrap_or(0);
                if val != expected {
                    return Err(format!("R1 mismatch: got {val}, expected {expected}"));
                }
                break;
            }
            op_steps = op_steps.saturating_add(1);
            if out.starts_with("save ") {
                op_saves = op_saves.saturating_add(1);
            }
            if op_steps > 3000 {
                return Err("R4 op exceeded 3000 steps".to_owned());
            }
            if op_saves > 10 {
                return Err("R5 op exceeded 10 saves".to_owned());
            }
            msg = mem.exec(&out)?;
        }
    }
    Ok(())
}

fn check_no_hole_on_crash(factory: fn() -> Machine) -> Result<(), String> {
    let mut mem = Memory::new();
    let mut m0 = factory();
    let mut msg = "start 0 2".to_owned();
    loop {
        let out = m0.answer(&msg);
        if out.starts_with("ready ") {
            break;
        }
        msg = mem.exec(&out)?;
    }

    msg = "put 42".to_owned();
    loop {
        let out = m0.answer(&msg);
        if out == "done" {
            break;
        }
        msg = mem.exec(&out)?;
    }

    let mut m1 = factory();
    msg = "start 1 2".to_owned();
    loop {
        let out = m1.answer(&msg);
        if out.starts_with("ready ") {
            break;
        }
        msg = mem.exec(&out)?;
    }

    msg = "put 99".to_owned();
    loop {
        let out = m1.answer(&msg);
        if out == "done" {
            break;
        }
        msg = mem.exec(&out)?;
    }

    mem.crash_with_seed(1);

    let mut m0_after = factory();
    msg = "start 0 2".to_owned();
    loop {
        let out = m0_after.answer(&msg);
        if out.starts_with("ready ") {
            if out != "ready 1 0" {
                return Err(format!("R2 hole detected: {out}"));
            }
            break;
        }
        msg = mem.exec(&out)?;
    }
    Ok(())
}

fn steps_strategy() -> impl Strategy<Value = Vec<ScheduleStep>> {
    let step = prop_oneof![
        8 => (0..MAX_THREADS).prop_map(ScheduleStep::Step),
        1 => (0_usize..1000).prop_map(ScheduleStep::Crash),
    ];
    prop::collection::vec(step, 1..250)
}

fn payloads_strategy() -> impl Strategy<Value = Vec<ThreadAction>> {
    let act = prop_oneof![
        (1_u32..=1_000_000).prop_map(ThreadAction::Put),
        Just(ThreadAction::Take),
    ];
    prop::collection::vec(act, 1..40)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn random_schedules_and_crashes_preserve_invariants(
        n_threads in 1_usize..=MAX_THREADS,
        steps in steps_strategy(),
        payloads in payloads_strategy(),
    ) {
        prop_assert_eq!(run_world(n_threads, &steps, &payloads, Machine::new), Ok(()));
    }
}

#[test]
fn single_thread_r1_r4_r5_pass() {
    assert_eq!(check_single_thread_bounds(Machine::new), Ok(()));
}

#[test]
fn durable_prefix_survives_crash() {
    assert_eq!(check_no_hole_on_crash(Machine::new), Ok(()));
}

#[test]
fn mutation_without_save_prev_still_runs_cleanly_in_world() {
    assert_eq!(
        check_no_hole_on_crash(Machine::new_without_save_prev),
        Ok(())
    );
}
