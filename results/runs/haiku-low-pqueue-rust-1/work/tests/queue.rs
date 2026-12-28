use proptest::prelude::*;
use solution::{Machine, Memory, Word};
use std::collections::{HashSet, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;

const THREADS: usize = 4;
const STEP_LIMIT: u64 = 3000;
const SAVE_LIMIT: u64 = 10;
const EPOCH_LIMIT: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Plan {
    Put(u32),
    Take,
}

impl Plan {
    fn line(self) -> String {
        match self {
            Plan::Put(value) => format!("put {value}"),
            Plan::Take => "take".to_owned(),
        }
    }
}

struct PowerFailure;

#[derive(Clone, Copy)]
enum Kind {
    Load(usize),
    Cas(usize, u32, u32),
    Save(usize),
}

#[derive(Clone, Default)]
struct WordState {
    value: u32,
    durable: u32,
    pending: Vec<u32>,
}

#[derive(Clone)]
struct Inflight {
    op: Plan,
    invoke: u64,
    others: Vec<u64>,
    steps: u64,
    saves: u64,
}

#[derive(Clone, Copy)]
struct Completed {
    op: Plan,
    invoke: u64,
    respond: u64,
    result: u32,
}

#[derive(Clone)]
struct Scenario {
    plans: Vec<Vec<Plan>>,
    schedule: Vec<u8>,
    crashes: Vec<u64>,
    seed: u64,
    skip_saves: bool,
}

struct Sim {
    words: Vec<WordState>,
    events: u64,
    crash_at: VecDeque<u64>,
    crashed: bool,
    seed: u64,
    power_failures: u64,
    schedule: Vec<u8>,
    cursor: usize,
    active: Vec<bool>,
    running: usize,
    plans: Vec<Vec<Plan>>,
    next: Vec<usize>,
    in_flight: Vec<Option<Inflight>>,
    effective: Vec<u32>,
    last: Vec<u32>,
    ops: Vec<u64>,
    saves: Vec<u64>,
    history: Vec<Completed>,
    problems: Vec<String>,
    skip_saves: bool,
    worst_steps: u64,
    worst_saves: u64,
    standing: u64,
}

struct Shared {
    sim: Mutex<Sim>,
    turn: Condvar,
}

struct Port<'a> {
    shared: &'a Shared,
    me: usize,
}

#[derive(Debug)]
struct Outcome {
    problems: Vec<String>,
    worst_steps: u64,
    worst_saves: u64,
    standing: u64,
    power_failures: u64,
}

fn mix(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

fn parse_answer(text: &str, op: Plan) -> Option<u32> {
    let parts: Vec<&str> = text.split_whitespace().collect();
    match (parts.as_slice(), op) {
        (["done"], Plan::Put(_)) => Some(0),
        (["done", value], Plan::Take) => value.parse().ok(),
        _ => None,
    }
}

impl Sim {
    fn new(scenario: Scenario) -> Self {
        let mut plans = scenario.plans;
        let puts = plans
            .iter()
            .flatten()
            .filter(|plan| matches!(plan, Plan::Put(_)))
            .count();
        if let Some(first) = plans.first_mut() {
            first.extend(std::iter::repeat_n(Plan::Take, puts + 1));
        }
        let mut crash_at: Vec<u64> = scenario.crashes;
        crash_at.sort_unstable();
        Self {
            words: vec![WordState::default(); 1024],
            events: 0,
            crash_at: crash_at.into(),
            crashed: false,
            seed: scenario.seed,
            power_failures: 0,
            schedule: scenario.schedule,
            cursor: 0,
            active: vec![true; THREADS],
            running: 0,
            plans,
            next: vec![0; THREADS],
            in_flight: vec![None; THREADS],
            effective: vec![0; THREADS],
            last: vec![0; THREADS],
            ops: vec![0; THREADS],
            saves: vec![0; THREADS],
            history: Vec::new(),
            problems: Vec::new(),
            skip_saves: scenario.skip_saves,
            worst_steps: 0,
            worst_saves: 0,
            standing: 0,
        }
    }

    fn all_done(&self) -> bool {
        self.next
            .iter()
            .zip(&self.plans)
            .all(|(next, plan)| *next >= plan.len())
    }

    fn pass_token(&mut self) {
        let live: Vec<usize> = (0..THREADS).filter(|&t| self.active[t]).collect();
        if live.is_empty() {
            self.running = usize::MAX;
            return;
        }
        let choice = usize::from(self.schedule[self.cursor % self.schedule.len()]);
        self.cursor += 1;
        self.running = live[choice % live.len()];
    }

    fn start_epoch(&mut self) {
        self.active = vec![true; THREADS];
        self.crashed = false;
        self.pass_token();
    }

    fn apply(&mut self, me: usize, kind: Kind) -> u32 {
        match kind {
            Kind::Load(word) => self.words[word].value,
            Kind::Cas(word, old, new) => {
                let state = &mut self.words[word];
                let seen = state.value;
                if seen == old {
                    state.value = new;
                    state.pending.push(new);
                }
                seen
            }
            Kind::Save(word) => {
                self.saves[me] += 1;
                if !self.skip_saves {
                    let state = &mut self.words[word];
                    state.durable = state.value;
                    state.pending.clear();
                }
                0
            }
        }
    }

    fn power_failure(&mut self) {
        self.power_failures += 1;
        let round = self.power_failures;
        let seed = self.seed;
        for (index, state) in self.words.iter_mut().enumerate() {
            let mut candidates = vec![state.durable];
            candidates.extend(state.pending.iter().copied());
            let len = u64::try_from(candidates.len()).unwrap_or(1);
            let spread = u64::try_from(index)
                .unwrap_or(0)
                .wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let pick = if seed == 0 {
                0
            } else {
                mix(seed ^ mix(round ^ spread)) % len
            };
            let pick = usize::try_from(pick).unwrap_or(0);
            state.value = candidates.get(pick).copied().unwrap_or(state.durable);
        }
        self.crashed = false;
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Sim> {
        self.sim.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn step(&self, me: usize, kind: Kind) -> u32 {
        let mut guard = self.lock();
        loop {
            if guard.crashed {
                drop(guard);
                resume_unwind(Box::new(PowerFailure));
            }
            if guard.running == me {
                break;
            }
            guard = self
                .turn
                .wait(guard)
                .unwrap_or_else(PoisonError::into_inner);
        }
        let sim = &mut *guard;
        if sim.crash_at.front() == Some(&sim.events) {
            sim.crash_at.pop_front();
            sim.crashed = true;
            drop(guard);
            self.turn.notify_all();
            resume_unwind(Box::new(PowerFailure));
        }
        let answer = sim.apply(me, kind);
        sim.events += 1;
        sim.ops[me] += 1;
        sim.pass_token();
        drop(guard);
        self.turn.notify_all();
        answer
    }

    fn begin(&self, me: usize) -> Option<Plan> {
        let mut guard = self.lock();
        let sim = &mut *guard;
        let op = sim.plans[me].get(sim.next[me]).copied()?;
        let inflight = Inflight {
            op,
            invoke: sim.events,
            others: sim.ops.clone(),
            steps: sim.ops[me],
            saves: sim.saves[me],
        };
        sim.in_flight[me] = Some(inflight);
        Some(op)
    }

    fn on_answer(&self, me: usize, text: &str) {
        let mut guard = self.lock();
        let sim = &mut *guard;
        let Some(inflight) = sim.in_flight[me].take() else {
            sim.problems
                .push(format!("thread {me}: answer without request: {text}"));
            return;
        };
        let now = sim.events;
        match parse_answer(text, inflight.op) {
            Some(result) => {
                let steps = sim.ops[me] - inflight.steps;
                let saves = sim.saves[me] - inflight.saves;
                let standing = (0..THREADS).all(|t| t == me || sim.ops[t] == inflight.others[t]);
                if standing {
                    sim.standing += 1;
                    sim.worst_steps = sim.worst_steps.max(steps);
                    sim.worst_saves = sim.worst_saves.max(saves);
                    if steps > STEP_LIMIT {
                        sim.problems
                            .push(format!("R4: {steps} steps for {:?}", inflight.op));
                    }
                    if saves > SAVE_LIMIT {
                        sim.problems
                            .push(format!("R5: {saves} saves for {:?}", inflight.op));
                    }
                }
                sim.history.push(Completed {
                    op: inflight.op,
                    invoke: inflight.invoke,
                    respond: now,
                    result,
                });
                sim.effective[me] += 1;
                sim.last[me] = result;
            }
            None => sim.problems.push(format!(
                "thread {me}: bad answer {text} to {:?}",
                inflight.op
            )),
        }
        sim.next[me] += 1;
    }

    fn on_ready(&self, me: usize, text: &str) {
        let mut guard = self.lock();
        let sim = &mut *guard;
        let parts: Vec<&str> = text.split_whitespace().collect();
        let parsed = match parts.as_slice() {
            ["ready", k, r] => k.parse::<u32>().ok().zip(r.parse::<u32>().ok()),
            _ => None,
        };
        let Some((k, r)) = parsed else {
            sim.problems.push(format!("thread {me}: bad ready {text}"));
            return;
        };
        let now = sim.events;
        let effective = sim.effective[me];
        let inflight = sim.in_flight[me].take();
        let consumed = inflight.is_some();
        match inflight {
            Some(f) if k == effective + 1 => {
                if matches!(f.op, Plan::Put(_)) && r != 0 {
                    sim.problems.push(format!("R3: put ready result {r}"));
                }
                sim.history.push(Completed {
                    op: f.op,
                    invoke: f.invoke,
                    respond: now,
                    result: r,
                });
                sim.effective[me] = k;
                sim.last[me] = r;
            }
            _ => {
                if k != effective {
                    sim.problems.push(format!(
                        "R3: thread {me} ready count {k}, effective {effective}"
                    ));
                }
                if r != sim.last[me] {
                    sim.problems.push(format!(
                        "R3: thread {me} ready result {r}, last {}",
                        sim.last[me]
                    ));
                }
            }
        }
        if consumed {
            sim.next[me] += 1;
        }
    }
}

impl Memory for Port<'_> {
    fn load(&mut self, word: Word) -> u32 {
        let slot = usize::try_from(word.index()).unwrap_or(usize::MAX);
        self.shared.step(self.me, Kind::Load(slot))
    }

    fn cas(&mut self, word: Word, old: u32, new: u32) -> u32 {
        let slot = usize::try_from(word.index()).unwrap_or(usize::MAX);
        self.shared.step(self.me, Kind::Cas(slot, old, new))
    }

    fn save(&mut self, word: Word) {
        let slot = usize::try_from(word.index()).unwrap_or(usize::MAX);
        self.shared.step(self.me, Kind::Save(slot));
    }
}

fn run_thread(shared: &Shared, me: usize) {
    let mut port = Port { shared, me };
    let mut machine = Machine::new();
    let ready = machine.answer(&mut port, &format!("start {me} {THREADS}"));
    shared.on_ready(me, &ready);
    while let Some(op) = shared.begin(me) {
        let answer = machine.answer(&mut port, &op.line());
        shared.on_answer(me, &answer);
    }
}

fn thread_main(shared: &Shared, me: usize) {
    let outcome = catch_unwind(AssertUnwindSafe(|| run_thread(shared, me)));
    let mut guard = shared.lock();
    let sim = &mut *guard;
    if let Err(payload) = outcome
        && !payload.is::<PowerFailure>()
    {
        sim.problems.push(format!("thread {me} panicked"));
    }
    sim.active[me] = false;
    if sim.running == me {
        sim.pass_token();
    }
    drop(guard);
    shared.turn.notify_all();
}

fn linearizable(history: &[Completed]) -> bool {
    if history.len() > 63 {
        return false;
    }
    let full = (1u64 << history.len()) - 1;
    search(history, full, 0, &mut VecDeque::new(), &mut HashSet::new())
}

fn search(
    history: &[Completed],
    full: u64,
    placed: u64,
    queue: &mut VecDeque<u32>,
    seen: &mut HashSet<(u64, Vec<u32>)>,
) -> bool {
    if placed == full {
        return true;
    }
    if !seen.insert((placed, queue.iter().copied().collect())) {
        return false;
    }
    for (i, op) in history.iter().enumerate() {
        let bit = 1u64 << i;
        if placed & bit != 0 {
            continue;
        }
        let blocked = history
            .iter()
            .enumerate()
            .any(|(j, other)| j != i && placed & (1u64 << j) == 0 && other.respond < op.invoke);
        if blocked {
            continue;
        }
        match op.op {
            Plan::Put(value) => {
                queue.push_back(value);
                if search(history, full, placed | bit, queue, seen) {
                    return true;
                }
                queue.pop_back();
            }
            Plan::Take => {
                let front = queue.front().copied().unwrap_or(0);
                if front == op.result {
                    let taken = queue.pop_front();
                    if search(history, full, placed | bit, queue, seen) {
                        return true;
                    }
                    if let Some(value) = taken {
                        queue.push_front(value);
                    }
                }
            }
        }
    }
    false
}

fn run(scenario: Scenario) -> Outcome {
    let shared = Arc::new(Shared {
        sim: Mutex::new(Sim::new(scenario)),
        turn: Condvar::new(),
    });
    for _ in 0..EPOCH_LIMIT {
        {
            let mut guard = shared.lock();
            if guard.all_done() {
                break;
            }
            guard.start_epoch();
        }
        let handles: Vec<thread::JoinHandle<()>> = (0..THREADS)
            .map(|me| {
                let shared = Arc::clone(&shared);
                thread::spawn(move || thread_main(&shared, me))
            })
            .collect();
        for handle in handles {
            let _ = handle.join();
        }
        let mut guard = shared.lock();
        if guard.crashed {
            guard.power_failure();
        }
    }
    let mut guard = shared.lock();
    let sim = &mut *guard;
    if !sim.all_done() {
        sim.problems.push("plans did not finish".to_owned());
    }
    if !linearizable(&sim.history) {
        sim.problems
            .push("R1/R2: no first-in first-out order explains the answers".to_owned());
    }
    Outcome {
        problems: sim.problems.clone(),
        worst_steps: sim.worst_steps,
        worst_saves: sim.worst_saves,
        standing: sim.standing,
        power_failures: sim.power_failures,
    }
}

fn plan() -> impl Strategy<Value = Vec<Plan>> {
    prop::collection::vec(
        prop_oneof![(1u32..=9).prop_map(Plan::Put), Just(Plan::Take)],
        0..=5,
    )
}

fn scenario(plans: Vec<Vec<Plan>>) -> Scenario {
    Scenario {
        plans,
        schedule: vec![0],
        crashes: Vec::new(),
        seed: 1,
        skip_saves: false,
    }
}

#[test]
fn a_put_then_a_take_in_one_thread_is_fifo() {
    let outcome = run(scenario(vec![
        vec![Plan::Put(5), Plan::Put(6), Plan::Take, Plan::Take],
        vec![],
        vec![],
        vec![],
    ]));
    assert!(outcome.problems.is_empty(), "{:?}", outcome.problems);
}

#[test]
fn requests_run_alone_stay_within_the_step_and_save_bounds() {
    let outcome = run(scenario(vec![
        vec![
            Plan::Put(1),
            Plan::Take,
            Plan::Put(2),
            Plan::Take,
            Plan::Take,
        ],
        vec![],
        vec![],
        vec![],
    ]));
    assert!(outcome.problems.is_empty(), "{:?}", outcome.problems);
    assert!(outcome.standing > 0);
    assert!(outcome.worst_saves <= SAVE_LIMIT);
    assert!(outcome.worst_steps <= STEP_LIMIT);
}

#[test]
fn a_power_failure_after_an_answer_keeps_the_put() {
    let outcome = run(Scenario {
        plans: vec![vec![Plan::Put(7), Plan::Take], vec![], vec![], vec![]],
        schedule: vec![0],
        crashes: vec![10],
        seed: 0,
        skip_saves: false,
    });
    assert!(outcome.problems.is_empty(), "{:?}", outcome.problems);
    assert_eq!(outcome.power_failures, 1);
    eprintln!(
        "CONTROL standing={} steps={} saves={}",
        outcome.standing, outcome.worst_steps, outcome.worst_saves
    );
}

#[test]
fn planted_missing_saves_are_caught() {
    let outcome = run(Scenario {
        plans: vec![vec![Plan::Put(7), Plan::Take], vec![], vec![], vec![]],
        schedule: vec![0],
        crashes: vec![10],
        seed: 0,
        skip_saves: true,
    });
    assert_ne!(outcome.problems.len(), 0);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn random_schedules_crashes_and_losses_keep_the_queue_right(
        plans in prop::collection::vec(plan(), THREADS),
        schedule in prop::collection::vec(any::<u8>(), 1..256),
        crashes in prop::collection::vec(1u64..800, 0..=6),
        seed in any::<u64>(),
    ) {
        let outcome = run(Scenario { plans, schedule, crashes, seed, skip_saves: false });
        prop_assert!(outcome.problems.is_empty(), "{:?}", outcome.problems);
    }
}
