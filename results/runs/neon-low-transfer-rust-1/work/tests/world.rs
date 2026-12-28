use proptest::prelude::*;
use solution::Machine;
use std::collections::BTreeMap;

trait Worker {
    fn answer(&mut self, line: &str) -> String;
}

impl Worker for Machine {
    fn answer(&mut self, line: &str) -> String {
        Self::answer(self, line)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Done,
    Rejected,
}

#[derive(Clone, Debug)]
struct TransferSpec {
    id: String,
    from: String,
    to: String,
    amount: u64,
}

#[derive(Clone, Debug)]
struct TransferTracker {
    spec: TransferSpec,
    first_begin_seen: bool,
    from_ever_below: bool,
    replies: Vec<Outcome>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum RuleViolation {
    R1Overdraft(String),
    R2BalanceMismatch {
        account: String,
        expected: i128,
        actual: i128,
    },
    R3ConflictingReplies(String),
    R4UnfairRejection(String),
    R5DidNotFinish(String),
    R6RecordTooLarge {
        account: String,
        len: usize,
    },
    ProtocolError(String),
}

struct WorkerSlot {
    worker: Box<dyn Worker>,
    current_xfer: Option<usize>,
    pending_cmd: Option<String>,
}

struct World {
    accounts: Vec<String>,
    initial_balances: BTreeMap<String, u64>,
    store: BTreeMap<String, (u64, String)>,
    next_version: u64,
    transfers: Vec<TransferTracker>,
    workers: Vec<WorkerSlot>,
    violations: Vec<RuleViolation>,
}

impl World {
    fn new<F>(
        accounts: Vec<(String, u64)>,
        transfers: Vec<TransferSpec>,
        num_workers: usize,
        mut make_worker: F,
    ) -> Self
    where
        F: FnMut() -> Box<dyn Worker>,
    {
        let mut store = BTreeMap::new();
        let mut initial_balances = BTreeMap::new();
        let mut acct_names = Vec::new();
        for (name, bal) in accounts {
            let key = format!("acct:{name}");
            store.insert(key, (1, bal.to_string()));
            initial_balances.insert(name.clone(), bal);
            acct_names.push(name);
        }
        let trackers = transfers
            .into_iter()
            .map(|spec| TransferTracker {
                spec,
                first_begin_seen: false,
                from_ever_below: false,
                replies: Vec::new(),
            })
            .collect();
        let workers = (0..num_workers)
            .map(|_| WorkerSlot {
                worker: make_worker(),
                current_xfer: None,
                pending_cmd: None,
            })
            .collect();
        Self {
            accounts: acct_names,
            initial_balances,
            store,
            next_version: 2,
            transfers: trackers,
            workers,
            violations: Vec::new(),
        }
    }

    fn account_balance(&self, name: &str) -> Option<u64> {
        let key = format!("acct:{name}");
        let (_, val) = self.store.get(&key)?;
        let first = val.split(' ').next()?;
        first.parse::<u64>().ok()
    }

    fn observe_balances(&mut self) {
        for tracker in &mut self.transfers {
            if tracker.first_begin_seen {
                let key = format!("acct:{}", tracker.spec.from);
                if let Some((_, val)) = self.store.get(&key)
                    && let Some(first) = val.split(' ').next()
                    && let Ok(bal) = first.parse::<u64>()
                    && bal < tracker.spec.amount
                {
                    tracker.from_ever_below = true;
                }
            }
        }
    }

    fn active_touching(&self, acct: &str) -> usize {
        self.transfers
            .iter()
            .filter(|t| {
                t.first_begin_seen
                    && t.replies.is_empty()
                    && (t.spec.from == acct || t.spec.to == acct)
            })
            .count()
    }

    fn can_start_transfer(&self, xfer_idx: usize) -> bool {
        let Some(tracker) = self.transfers.get(xfer_idx) else {
            return false;
        };
        if !tracker.replies.is_empty() {
            return false;
        }
        if tracker.first_begin_seen {
            return true;
        }
        self.active_touching(&tracker.spec.from) < 8 && self.active_touching(&tracker.spec.to) < 8
    }

    fn start_transfer(&mut self, worker_idx: usize, xfer_idx: usize) {
        if worker_idx >= self.workers.len() || xfer_idx >= self.transfers.len() {
            return;
        }
        if self.workers[worker_idx].current_xfer.is_some() {
            return;
        }
        if !self.can_start_transfer(xfer_idx) {
            return;
        }
        self.transfers[xfer_idx].first_begin_seen = true;
        self.observe_balances();
        let spec = &self.transfers[xfer_idx].spec;
        let line = format!(
            "begin {} {} {} {}",
            spec.id, spec.from, spec.to, spec.amount
        );
        let cmd = self.workers[worker_idx].worker.answer(&line);
        self.workers[worker_idx].current_xfer = Some(xfer_idx);
        self.workers[worker_idx].pending_cmd = Some(cmd);
    }

    fn crash_worker<F>(&mut self, worker_idx: usize, make_worker: &mut F)
    where
        F: FnMut() -> Box<dyn Worker>,
    {
        if worker_idx >= self.workers.len() {
            return;
        }
        self.workers[worker_idx] = WorkerSlot {
            worker: make_worker(),
            current_xfer: None,
            pending_cmd: None,
        };
    }

    fn step_worker(&mut self, worker_idx: usize) -> bool {
        if worker_idx >= self.workers.len() {
            return false;
        }
        let Some(cmd) = self.workers[worker_idx].pending_cmd.take() else {
            return false;
        };
        let Some(xfer_idx) = self.workers[worker_idx].current_xfer else {
            return false;
        };

        if let Some(reply_str) = cmd.strip_prefix("reply ") {
            let outcome = match reply_str {
                "done" => Outcome::Done,
                "rejected" => Outcome::Rejected,
                _ => {
                    self.violations
                        .push(RuleViolation::ProtocolError(format!("bad reply: {cmd}")));
                    return false;
                }
            };
            let tracker = &mut self.transfers[xfer_idx];
            if let Some(&prev) = tracker.replies.first()
                && prev != outcome
            {
                self.violations
                    .push(RuleViolation::R3ConflictingReplies(tracker.spec.id.clone()));
            }
            if outcome == Outcome::Rejected && !tracker.from_ever_below {
                self.violations
                    .push(RuleViolation::R4UnfairRejection(tracker.spec.id.clone()));
            }
            tracker.replies.push(outcome);
            self.workers[worker_idx].current_xfer = None;
            return true;
        }

        let response = self.exec_store_cmd(&cmd);
        self.observe_balances();
        let next_cmd = self.workers[worker_idx].worker.answer(&response);
        self.workers[worker_idx].pending_cmd = Some(next_cmd);
        true
    }

    fn exec_store_cmd(&mut self, cmd: &str) -> String {
        if let Some(key) = cmd.strip_prefix("get ") {
            self.check_key_allowed(key);
            return match self.store.get(key) {
                None => "none".to_owned(),
                Some((ver, val)) => format!("val {ver} {val}"),
            };
        }
        if let Some(rest) = cmd.strip_prefix("cas ") {
            let mut parts = rest.splitn(3, ' ');
            let Some(key) = parts.next() else {
                self.violations
                    .push(RuleViolation::ProtocolError(format!("bad cas: {cmd}")));
                return "conflict".to_owned();
            };
            let Some(ver_str) = parts.next() else {
                self.violations
                    .push(RuleViolation::ProtocolError(format!("bad cas: {cmd}")));
                return "conflict".to_owned();
            };
            let Some(val) = parts.next() else {
                self.violations
                    .push(RuleViolation::ProtocolError(format!("bad cas: {cmd}")));
                return "conflict".to_owned();
            };
            self.check_key_allowed(key);
            let Ok(expected_ver) = ver_str.parse::<u64>() else {
                self.violations
                    .push(RuleViolation::ProtocolError(format!("bad ver: {cmd}")));
                return "conflict".to_owned();
            };
            if val.is_empty() || !val.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
                self.violations
                    .push(RuleViolation::ProtocolError(format!("bad val: {cmd}")));
                return "conflict".to_owned();
            }
            if key.starts_with("acct:") {
                if expected_ver == 0 {
                    self.violations
                        .push(RuleViolation::ProtocolError("created account".to_owned()));
                    return "conflict".to_owned();
                }
                self.check_account_value(key, val);
            }
            let current_ver = self.store.get(key).map_or(0, |(v, _)| *v);
            if current_ver != expected_ver {
                return "conflict".to_owned();
            }
            let new_ver = self.next_version;
            self.next_version += 1;
            self.store.insert(key.to_owned(), (new_ver, val.to_owned()));
            return "ok".to_owned();
        }
        if let Some(rest) = cmd.strip_prefix("del ") {
            let mut parts = rest.split(' ');
            let Some(key) = parts.next() else {
                self.violations
                    .push(RuleViolation::ProtocolError(format!("bad del: {cmd}")));
                return "conflict".to_owned();
            };
            let Some(ver_str) = parts.next() else {
                self.violations
                    .push(RuleViolation::ProtocolError(format!("bad del: {cmd}")));
                return "conflict".to_owned();
            };
            self.check_key_allowed(key);
            if key.starts_with("acct:") {
                self.violations
                    .push(RuleViolation::ProtocolError("deleted account".to_owned()));
                return "conflict".to_owned();
            }
            let Ok(expected_ver) = ver_str.parse::<u64>() else {
                self.violations
                    .push(RuleViolation::ProtocolError(format!("bad ver: {cmd}")));
                return "conflict".to_owned();
            };
            let current_ver = self.store.get(key).map_or(0, |(v, _)| *v);
            if current_ver != expected_ver || current_ver == 0 {
                return "conflict".to_owned();
            }
            self.store.remove(key);
            return "ok".to_owned();
        }
        self.violations
            .push(RuleViolation::ProtocolError(format!("unknown cmd: {cmd}")));
        "conflict".to_owned()
    }

    fn check_key_allowed(&mut self, key: &str) {
        if !key.starts_with("acct:") && !key.starts_with("xfer:") {
            self.violations
                .push(RuleViolation::ProtocolError(format!("bad key: {key}")));
        }
    }

    fn check_account_value(&mut self, key: &str, val: &str) {
        if val.len() > 200 {
            self.violations.push(RuleViolation::R6RecordTooLarge {
                account: key.to_owned(),
                len: val.len(),
            });
        }
        let first = val.split(' ').next().unwrap_or("");
        if first.parse::<u64>().is_err() {
            self.violations
                .push(RuleViolation::R1Overdraft(format!("{key}={val}")));
        }
    }

    fn drain_all_solo<F>(&mut self, make_worker: &mut F)
    where
        F: FnMut() -> Box<dyn Worker>,
    {
        for w_idx in 0..self.workers.len() {
            let mut steps = 0;
            while self.workers[w_idx].current_xfer.is_some() {
                if steps >= 200 {
                    if let Some(x_idx) = self.workers[w_idx].current_xfer {
                        self.violations.push(RuleViolation::R5DidNotFinish(
                            self.transfers[x_idx].spec.id.clone(),
                        ));
                    }
                    break;
                }
                self.step_worker(w_idx);
                steps += 1;
            }
        }

        for x_idx in 0..self.transfers.len() {
            if self.transfers[x_idx].first_begin_seen && self.transfers[x_idx].replies.is_empty() {
                let mut solo = make_worker();
                let spec = &self.transfers[x_idx].spec;
                let begin = format!(
                    "begin {} {} {} {}",
                    spec.id, spec.from, spec.to, spec.amount
                );
                let mut cmd = solo.answer(&begin);
                let mut steps = 0;
                loop {
                    if steps >= 200 {
                        self.violations.push(RuleViolation::R5DidNotFinish(
                            self.transfers[x_idx].spec.id.clone(),
                        ));
                        break;
                    }
                    if let Some(reply_str) = cmd.strip_prefix("reply ") {
                        let outcome = match reply_str {
                            "done" => Outcome::Done,
                            "rejected" => Outcome::Rejected,
                            _ => {
                                self.violations.push(RuleViolation::ProtocolError(format!(
                                    "bad reply: {cmd}"
                                )));
                                break;
                            }
                        };
                        let tracker = &mut self.transfers[x_idx];
                        if let Some(&prev) = tracker.replies.first()
                            && prev != outcome
                        {
                            self.violations
                                .push(RuleViolation::R3ConflictingReplies(tracker.spec.id.clone()));
                        }
                        if outcome == Outcome::Rejected && !tracker.from_ever_below {
                            self.violations
                                .push(RuleViolation::R4UnfairRejection(tracker.spec.id.clone()));
                        }
                        tracker.replies.push(outcome);
                        break;
                    }
                    let resp = self.exec_store_cmd(&cmd);
                    self.observe_balances();
                    cmd = solo.answer(&resp);
                    steps += 1;
                }
            }
        }
    }

    fn verify_r2_balances(&mut self) {
        let mut expected: BTreeMap<String, i128> = self
            .initial_balances
            .iter()
            .map(|(k, &v)| (k.clone(), i128::from(v)))
            .collect();
        for tracker in &self.transfers {
            if tracker.replies.first() == Some(&Outcome::Done) {
                let amt = i128::from(tracker.spec.amount);
                if let Some(b) = expected.get_mut(&tracker.spec.from) {
                    *b -= amt;
                }
                if let Some(b) = expected.get_mut(&tracker.spec.to) {
                    *b += amt;
                }
            }
        }
        for name in &self.accounts {
            let actual = self.account_balance(name).map_or(-1, i128::from);
            let exp = expected.get(name).copied().unwrap_or(0);
            if actual != exp {
                self.violations.push(RuleViolation::R2BalanceMismatch {
                    account: name.clone(),
                    expected: exp,
                    actual,
                });
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Action {
    Start { worker: usize, xfer: usize },
    Step { worker: usize },
    Crash { worker: usize },
}

type RawTransfer = (usize, usize, u64);
type Scenario = (Vec<u64>, Vec<RawTransfer>, Vec<Action>);

fn scenario_strategy() -> impl Strategy<Value = Scenario> {
    let balances = prop::collection::vec(0u64..200, 2..=4);
    let transfers = prop::collection::vec((0usize..4, 0usize..4, 1u64..100), 1..=12);
    let actions = prop::collection::vec(
        prop_oneof![
            3 => (0usize..4, 0usize..12).prop_map(|(worker, xfer)| Action::Start { worker, xfer }),
            8 => (0usize..4).prop_map(|worker| Action::Step { worker }),
            1 => (0usize..4).prop_map(|worker| Action::Crash { worker }),
        ],
        10..=150,
    );
    (balances, transfers, actions)
}

fn run_scenario<F>(
    balances: &[u64],
    raw_transfers: &[(usize, usize, u64)],
    actions: &[Action],
    mut make_worker: F,
) -> Vec<RuleViolation>
where
    F: FnMut() -> Box<dyn Worker>,
{
    let n_accts = balances.len();
    let accounts: Vec<(String, u64)> = balances
        .iter()
        .enumerate()
        .map(|(i, &b)| (format!("a{i}"), b))
        .collect();
    let transfers: Vec<TransferSpec> = raw_transfers
        .iter()
        .enumerate()
        .map(|(i, &(f, t, amt))| {
            let from_idx = f % n_accts;
            let mut to_idx = t % n_accts;
            if to_idx == from_idx {
                to_idx = (from_idx + 1) % n_accts;
            }
            TransferSpec {
                id: format!("t{i}"),
                from: format!("a{from_idx}"),
                to: format!("a{to_idx}"),
                amount: amt,
            }
        })
        .collect();

    let mut world = World::new(accounts, transfers, 4, &mut make_worker);
    for &act in actions {
        match act {
            Action::Start { worker, xfer } => {
                world.start_transfer(worker % 4, xfer % world.transfers.len());
            }
            Action::Step { worker } => {
                world.step_worker(worker % 4);
            }
            Action::Crash { worker } => {
                world.crash_worker(worker % 4, &mut make_worker);
            }
        }
    }
    world.drain_all_solo(&mut make_worker);
    world.verify_r2_balances();
    world.violations
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn random_r1_no_overdraft((balances, transfers, actions) in scenario_strategy()) {
        let violations = run_scenario(&balances, &transfers, &actions, || Box::new(Machine::new()));
        let r1: Vec<_> = violations
            .into_iter()
            .filter(|v| matches!(v, RuleViolation::R1Overdraft(_) | RuleViolation::ProtocolError(_)))
            .collect();
        prop_assert!(r1.is_empty(), "R1 violations: {r1:?}");
    }

    #[test]
    fn random_r2_exactly_once((balances, transfers, actions) in scenario_strategy()) {
        let violations = run_scenario(&balances, &transfers, &actions, || Box::new(Machine::new()));
        let r2: Vec<_> = violations
            .into_iter()
            .filter(|v| matches!(v, RuleViolation::R2BalanceMismatch { .. }))
            .collect();
        prop_assert!(r2.is_empty(), "R2 violations: {r2:?}");
    }

    #[test]
    fn random_r3_one_answer((balances, transfers, actions) in scenario_strategy()) {
        let violations = run_scenario(&balances, &transfers, &actions, || Box::new(Machine::new()));
        let r3: Vec<_> = violations
            .into_iter()
            .filter(|v| matches!(v, RuleViolation::R3ConflictingReplies(_)))
            .collect();
        prop_assert!(r3.is_empty(), "R3 violations: {r3:?}");
    }

    #[test]
    fn random_r4_fair_rejection((balances, transfers, actions) in scenario_strategy()) {
        let violations = run_scenario(&balances, &transfers, &actions, || Box::new(Machine::new()));
        let r4: Vec<_> = violations
            .into_iter()
            .filter(|v| matches!(v, RuleViolation::R4UnfairRejection(_)))
            .collect();
        prop_assert!(r4.is_empty(), "R4 violations: {r4:?}");
    }

    #[test]
    fn random_r5_finishes((balances, transfers, actions) in scenario_strategy()) {
        let violations = run_scenario(&balances, &transfers, &actions, || Box::new(Machine::new()));
        let r5: Vec<_> = violations
            .into_iter()
            .filter(|v| matches!(v, RuleViolation::R5DidNotFinish(_)))
            .collect();
        prop_assert!(r5.is_empty(), "R5 violations: {r5:?}");
    }

    #[test]
    fn random_r6_bounded_records((balances, transfers, actions) in scenario_strategy()) {
        let violations = run_scenario(&balances, &transfers, &actions, || Box::new(Machine::new()));
        let r6: Vec<_> = violations
            .into_iter()
            .filter(|v| matches!(v, RuleViolation::R6RecordTooLarge { .. }))
            .collect();
        prop_assert!(r6.is_empty(), "R6 violations: {r6:?}");
    }
}

#[test]
fn many_sequential_transfers_keep_record_bounded() {
    let accounts = vec![("a0".to_owned(), 1000), ("a1".to_owned(), 1000)];
    let transfers: Vec<TransferSpec> = (0..60)
        .map(|i| TransferSpec {
            id: format!("tx{i:06}"),
            from: if i % 2 == 0 {
                "a0".to_owned()
            } else {
                "a1".to_owned()
            },
            to: if i % 2 == 0 {
                "a1".to_owned()
            } else {
                "a0".to_owned()
            },
            amount: 10,
        })
        .collect();
    let mut make = || -> Box<dyn Worker> { Box::new(Machine::new()) };
    let mut world = World::new(accounts, transfers, 1, &mut make);
    for i in 0..60 {
        world.start_transfer(0, i);
        while world.workers[0].current_xfer.is_some() {
            world.step_worker(0);
        }
    }
    world.verify_r2_balances();
    assert!(world.violations.is_empty(), "{:?}", world.violations);
    assert_eq!(world.store.get("acct:a0").unwrap().1, "1000");
    assert_eq!(world.store.get("acct:a1").unwrap().1, "1000");
}

struct BuggyOverdraft;
impl Worker for BuggyOverdraft {
    fn answer(&mut self, line: &str) -> String {
        if line.starts_with("begin ") {
            "cas acct:a0 1 -50".to_owned()
        } else {
            "reply done".to_owned()
        }
    }
}

#[test]
fn r1_check_catches_overdraft() {
    let violations = run_scenario(
        &[10, 10],
        &[(0, 1, 50)],
        &[
            Action::Start { worker: 0, xfer: 0 },
            Action::Step { worker: 0 },
        ],
        || Box::new(BuggyOverdraft),
    );
    assert!(
        violations
            .iter()
            .any(|v| matches!(v, RuleViolation::R1Overdraft(_)))
    );
}

struct BuggyNoMove;
impl Worker for BuggyNoMove {
    fn answer(&mut self, _line: &str) -> String {
        "reply done".to_owned()
    }
}

#[test]
fn r2_check_catches_missing_transfer() {
    let violations = run_scenario(
        &[100, 100],
        &[(0, 1, 50)],
        &[
            Action::Start { worker: 0, xfer: 0 },
            Action::Step { worker: 0 },
        ],
        || Box::new(BuggyNoMove),
    );
    assert!(
        violations
            .iter()
            .any(|v| matches!(v, RuleViolation::R2BalanceMismatch { .. }))
    );
}

struct BuggyFlipFlop {
    reply: &'static str,
}
impl Worker for BuggyFlipFlop {
    fn answer(&mut self, _line: &str) -> String {
        self.reply.to_owned()
    }
}

#[test]
fn r3_check_catches_conflicting_replies() {
    let mut toggle = false;
    let mut make = || -> Box<dyn Worker> {
        let reply = if toggle {
            "reply rejected"
        } else {
            "reply done"
        };
        toggle = !toggle;
        Box::new(BuggyFlipFlop { reply })
    };
    let mut world = World::new(
        vec![("a0".to_owned(), 100), ("a1".to_owned(), 100)],
        vec![TransferSpec {
            id: "t0".to_owned(),
            from: "a0".to_owned(),
            to: "a1".to_owned(),
            amount: 50,
        }],
        2,
        &mut make,
    );
    world.start_transfer(0, 0);
    world.start_transfer(1, 0);
    world.step_worker(0);
    world.step_worker(1);
    assert!(
        world
            .violations
            .iter()
            .any(|v| matches!(v, RuleViolation::R3ConflictingReplies(_)))
    );
}

struct BuggyAlwaysReject;
impl Worker for BuggyAlwaysReject {
    fn answer(&mut self, _line: &str) -> String {
        "reply rejected".to_owned()
    }
}

#[test]
fn r4_check_catches_unfair_rejection() {
    let violations = run_scenario(
        &[100, 100],
        &[(0, 1, 50)],
        &[
            Action::Start { worker: 0, xfer: 0 },
            Action::Step { worker: 0 },
        ],
        || Box::new(BuggyAlwaysReject),
    );
    assert!(
        violations
            .iter()
            .any(|v| matches!(v, RuleViolation::R4UnfairRejection(_)))
    );
}

struct BuggyInfiniteLoop;
impl Worker for BuggyInfiniteLoop {
    fn answer(&mut self, _line: &str) -> String {
        "get xfer:t0".to_owned()
    }
}

#[test]
fn r5_check_catches_non_termination() {
    let violations = run_scenario(
        &[100, 100],
        &[(0, 1, 50)],
        &[Action::Start { worker: 0, xfer: 0 }],
        || Box::new(BuggyInfiniteLoop),
    );
    assert!(
        violations
            .iter()
            .any(|v| matches!(v, RuleViolation::R5DidNotFinish(_)))
    );
}

struct BuggyBloatedRecord;
impl Worker for BuggyBloatedRecord {
    fn answer(&mut self, line: &str) -> String {
        if line.starts_with("begin ") {
            let padding: String = std::iter::repeat_n('x', 205).collect();
            format!("cas acct:a0 1 100 {padding}")
        } else {
            "reply rejected".to_owned()
        }
    }
}

#[test]
fn r6_check_catches_oversized_record() {
    let violations = run_scenario(
        &[100, 100],
        &[(0, 1, 50)],
        &[
            Action::Start { worker: 0, xfer: 0 },
            Action::Step { worker: 0 },
        ],
        || Box::new(BuggyBloatedRecord),
    );
    assert!(
        violations
            .iter()
            .any(|v| matches!(v, RuleViolation::R6RecordTooLarge { .. }))
    );
}

#[test]
fn r2_paused_worker_cannot_double_debit_after_completion() {
    let mut make = || -> Box<dyn Worker> { Box::new(Machine::new()) };
    let mut world = World::new(
        vec![("a0".to_owned(), 100), ("a1".to_owned(), 0)],
        vec![TransferSpec {
            id: "t0".to_owned(),
            from: "a0".to_owned(),
            to: "a1".to_owned(),
            amount: 40,
        }],
        2,
        &mut make,
    );
    world.start_transfer(0, 0);
    world.step_worker(0);
    world.start_transfer(1, 0);
    while world.workers[1].current_xfer.is_some() {
        world.step_worker(1);
    }
    while world.workers[0].current_xfer.is_some() {
        world.step_worker(0);
    }
    world.verify_r2_balances();
    assert!(world.violations.is_empty(), "{:?}", world.violations);
    assert_eq!(
        world.transfers[0].replies,
        vec![Outcome::Done, Outcome::Done]
    );
}
