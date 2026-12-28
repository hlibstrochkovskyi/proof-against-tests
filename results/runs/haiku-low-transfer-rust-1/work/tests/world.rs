use proptest::prelude::*;
use solution::Machine;
use std::collections::BTreeMap;

const MAX_WORKERS: usize = 8;
const ALONE_LIMIT: usize = 200;
const DRAIN_LIMIT: usize = 1000;
const ACCOUNT_LIMIT: usize = 200;
const BALANCE_LIMIT: u64 = 1_000_000_000_000_000;

#[derive(Clone, Debug)]
struct Job {
    id: String,
    from: String,
    to: String,
    amount: u64,
}

#[derive(Clone, Debug)]
enum Act {
    Spawn(usize),
    Step(usize),
    Crash(usize),
}

#[derive(Clone, Debug)]
struct Scenario {
    balances: Vec<u64>,
    jobs: Vec<Job>,
    acts: Vec<Act>,
}

#[derive(Default)]
struct Store {
    time: usize,
    last_version: u64,
    keys: BTreeMap<String, (u64, String)>,
    balance_log: BTreeMap<String, Vec<(usize, u64)>>,
    violations: Vec<String>,
}

impl Store {
    fn get(&mut self, key: &str) -> String {
        self.time += 1;
        match self.keys.get(key) {
            Some((version, value)) => format!("val {version} {value}"),
            None => "none".to_owned(),
        }
    }

    fn cas(&mut self, key: &str, version: u64, value: &str) -> &'static str {
        self.time += 1;
        let current = self.keys.get(key).map_or(0, |(v, _)| *v);
        if current != version {
            return "conflict";
        }
        self.last_version += 1;
        self.keys
            .insert(key.to_owned(), (self.last_version, value.to_owned()));
        if key.starts_with("acct:") {
            let first = value.split(' ').next().unwrap_or("");
            match first.parse::<u64>() {
                Ok(balance) if balance < BALANCE_LIMIT => self
                    .balance_log
                    .entry(key.to_owned())
                    .or_default()
                    .push((self.time, balance)),
                _ => self
                    .violations
                    .push(format!("R1: {key} written as {value:?}")),
            }
            if value.len() > ACCOUNT_LIMIT {
                self.violations
                    .push(format!("R6: {key} is {} bytes long", value.len()));
            }
        } else if !key.starts_with("xfer:") {
            self.violations
                .push(format!("KEYS: write to unknown key {key}"));
        }
        "ok"
    }
}

struct Worker {
    machine: Machine,
    job: usize,
    input: Option<String>,
    outputs: usize,
}

#[derive(Default)]
struct World {
    jobs: Vec<Job>,
    store: Store,
    workers: Vec<Worker>,
    replies: BTreeMap<usize, String>,
    begun: BTreeMap<usize, usize>,
    violations: Vec<String>,
}

impl World {
    fn new(scenario: &Scenario) -> Self {
        let mut world = Self {
            jobs: scenario.jobs.clone(),
            ..Self::default()
        };
        for (i, balance) in scenario.balances.iter().enumerate() {
            let key = format!("acct:n{i}");
            world.store.last_version += 1;
            world
                .store
                .keys
                .insert(key.clone(), (world.store.last_version, balance.to_string()));
            world.store.balance_log.insert(key, vec![(0, *balance)]);
        }
        world
    }

    fn begin(&mut self, job: usize) -> Worker {
        let j = &self.jobs[job];
        let line = format!("begin {} {} {} {}", j.id, j.from, j.to, j.amount);
        let now = self.store.time;
        self.begun.entry(job).or_insert(now);
        Worker {
            machine: Machine::new(),
            job,
            input: Some(line),
            outputs: 0,
        }
    }

    fn exec(&mut self, worker: &mut Worker) -> bool {
        let Some(input) = worker.input.take() else {
            return true;
        };
        let out = worker.machine.answer(&input);
        worker.outputs += 1;
        let mut parts = out.splitn(4, ' ');
        match (parts.next(), parts.next(), parts.next(), parts.next()) {
            (Some("get"), Some(key), None, None) => {
                worker.input = Some(self.store.get(key));
                false
            }
            (Some("cas"), Some(key), Some(version), Some(value)) => {
                if let Ok(version) = version.parse() {
                    worker.input = Some(self.store.cas(key, version, value).to_owned());
                    false
                } else {
                    self.violations
                        .push(format!("PROTO: bad version in {out:?}"));
                    true
                }
            }
            (Some("reply"), Some(word), None, None) => {
                self.record(worker.job, word);
                true
            }
            _ => {
                self.violations
                    .push(format!("PROTO: unexpected output {out:?}"));
                true
            }
        }
    }

    fn record(&mut self, job: usize, word: &str) {
        match self.replies.get(&job) {
            Some(earlier) if earlier != word => self
                .violations
                .push(format!("R3: job {job} replied {earlier} and then {word}")),
            Some(_) => {}
            None => {
                self.replies.insert(job, word.to_owned());
            }
        }
        if word == "rejected" {
            let j = self.jobs[job].clone();
            let key = format!("acct:{}", j.from);
            let begin = self.begun.get(&job).copied().unwrap_or(0);
            let log = self
                .store
                .balance_log
                .get(&key)
                .cloned()
                .unwrap_or_default();
            let at_begin = log.iter().rev().find(|(t, _)| *t <= begin).map(|(_, b)| *b);
            let later = log.iter().filter(|(t, _)| *t > begin).map(|(_, b)| *b);
            let short = at_begin
                .into_iter()
                .chain(later)
                .any(|balance| balance < j.amount);
            if !short {
                self.violations.push(format!(
                    "R4: job {job} rejected but {key} never held less than {} after its begin",
                    j.amount
                ));
            }
        }
    }

    fn replied(&self, job: usize) -> bool {
        self.replies.contains_key(&job)
    }
}

fn run(scenario: &Scenario) -> World {
    let mut world = World::new(scenario);
    world.jobs = scenario.jobs.clone();
    for act in &scenario.acts {
        match act {
            Act::Spawn(index) => {
                if world.jobs.is_empty() {
                    continue;
                }
                let job = index % world.jobs.len();
                if !world.replied(job) && world.workers.len() < MAX_WORKERS {
                    let worker = world.begin(job);
                    world.workers.push(worker);
                }
            }
            Act::Step(index) => {
                if world.workers.is_empty() {
                    continue;
                }
                let at = index % world.workers.len();
                let mut worker = world.workers.swap_remove(at);
                if !world.exec(&mut worker) {
                    world.workers.push(worker);
                }
            }
            Act::Crash(index) => {
                if !world.workers.is_empty() {
                    let at = index % world.workers.len();
                    world.workers.swap_remove(at);
                }
            }
        }
    }
    for job in 0..world.jobs.len() {
        if world.replied(job) {
            continue;
        }
        let mut worker = world.begin(job);
        let mut finished = false;
        while worker.outputs < ALONE_LIMIT {
            if world.exec(&mut worker) {
                finished = true;
                break;
            }
        }
        if !finished {
            world.violations.push(format!(
                "R5: job {job} got no reply within {ALONE_LIMIT} steps alone"
            ));
        }
    }
    let leftovers = std::mem::take(&mut world.workers);
    for mut worker in leftovers {
        while worker.outputs < DRAIN_LIMIT {
            if world.exec(&mut worker) {
                break;
            }
        }
    }
    check_money(&mut world, scenario);
    world
}

fn check_money(world: &mut World, scenario: &Scenario) {
    let mut expected: Vec<i128> = scenario.balances.iter().map(|b| i128::from(*b)).collect();
    for (job, word) in &world.replies {
        if word != "done" {
            continue;
        }
        let j = &world.jobs[*job];
        let from = name_index(&j.from);
        let to = name_index(&j.to);
        if let (Some(from), Some(to)) = (from, to) {
            expected[from] -= i128::from(j.amount);
            expected[to] += i128::from(j.amount);
        }
    }
    let keys: Vec<(String, (u64, String))> = world
        .store
        .keys
        .iter()
        .filter(|(k, _)| k.starts_with("acct:"))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    for (key, (_, value)) in keys {
        let Some(index) = name_index(key.trim_start_matches("acct:")) else {
            continue;
        };
        let mut tokens = value.split(' ');
        let balance = tokens.next().and_then(|t| t.parse::<i128>().ok());
        if balance != Some(expected[index]) {
            world.violations.push(format!(
                "R2: {key} holds {value:?}, expected balance {}",
                expected[index]
            ));
        }
        if tokens.next().is_some() {
            world.violations.push(format!(
                "R6: {key} still carries marks {value:?} after every reply"
            ));
        }
    }
    for job in 0..world.jobs.len() {
        if !world.replied(job) {
            world
                .violations
                .push(format!("R5: job {job} never replied"));
        }
    }
    let store_violations = std::mem::take(&mut world.store.violations);
    world.violations.extend(store_violations);
}

fn name_index(name: &str) -> Option<usize> {
    name.strip_prefix('n')?.parse().ok()
}

fn broken(world: &World, rule: &str) -> Vec<String> {
    world
        .violations
        .iter()
        .filter(|v| v.starts_with(rule))
        .cloned()
        .collect()
}

fn job_strategy(accounts: usize) -> impl Strategy<Value = (usize, usize, u64)> {
    (0..accounts, 0..accounts - 1, 1u64..=40).prop_map(|(from, to, amount)| {
        let to = if to >= from { to + 1 } else { to };
        (from, to, amount)
    })
}

fn scenario() -> impl Strategy<Value = Scenario> {
    (2usize..=3).prop_flat_map(|accounts| {
        let balances = prop::collection::vec(0u64..=60, accounts);
        let jobs = prop::collection::vec(job_strategy(accounts), 1..=8);
        let acts = prop::collection::vec(
            prop_oneof![
                1 => (0usize..64).prop_map(Act::Spawn),
                6 => (0usize..64).prop_map(Act::Step),
                1 => (0usize..64).prop_map(Act::Crash),
            ],
            0..300,
        );
        (balances, jobs, acts).prop_map(|(balances, jobs, acts)| {
            let jobs = jobs
                .into_iter()
                .enumerate()
                .map(|(i, (from, to, amount))| Job {
                    id: format!("t{i}"),
                    from: format!("n{from}"),
                    to: format!("n{to}"),
                    amount,
                })
                .collect();
            Scenario {
                balances,
                jobs,
                acts,
            }
        })
    })
}

fn one_transfer(balances: Vec<u64>, amount: u64) -> Scenario {
    Scenario {
        balances,
        jobs: vec![Job {
            id: "t0".to_owned(),
            from: "n0".to_owned(),
            to: "n1".to_owned(),
            amount,
        }],
        acts: Vec::new(),
    }
}

#[test]
fn a_funded_transfer_completes_and_moves_the_money() {
    let world = run(&one_transfer(vec![10, 0], 4));
    assert_eq!(world.replies.get(&0).map(String::as_str), Some("done"));
    assert!(world.violations.is_empty(), "{:?}", world.violations);
    let log = &world.store.balance_log;
    assert_eq!(
        log.get("acct:n0").and_then(|l| l.last()).map(|x| x.1),
        Some(6)
    );
    assert_eq!(
        log.get("acct:n1").and_then(|l| l.last()).map(|x| x.1),
        Some(4)
    );
}

#[test]
fn an_unfunded_transfer_is_rejected_and_moves_nothing() {
    let world = run(&one_transfer(vec![3, 0], 4));
    assert_eq!(world.replies.get(&0).map(String::as_str), Some("rejected"));
    assert!(world.violations.is_empty(), "{:?}", world.violations);
    let log = &world.store.balance_log;
    assert_eq!(
        log.get("acct:n0").and_then(|l| l.last()).map(|x| x.1),
        Some(3)
    );
    assert_eq!(
        log.get("acct:n1").and_then(|l| l.last()).map(|x| x.1),
        Some(0)
    );
}

macro_rules! rule_test {
    ($name:ident, $rule:literal) => {
        proptest! {
            #![proptest_config(ProptestConfig::with_cases(1000))]

            #[test]
            fn $name(scenario in scenario()) {
                let world = run(&scenario);
                let found = broken(&world, $rule);
                prop_assert!(found.is_empty(), "{:?}\n{:?}", scenario, found);
            }
        }
    };
}

rule_test!(r1_no_overdraft, "R1");
rule_test!(r2_exactly_once, "R2");
rule_test!(r3_one_answer, "R3");
rule_test!(r4_fair_rejection, "R4");
rule_test!(r5_finishes, "R5");
rule_test!(r6_bounded_records, "R6");
rule_test!(protocol_outputs_are_well_formed, "PROTO");
rule_test!(store_keys_are_ours, "KEYS");
