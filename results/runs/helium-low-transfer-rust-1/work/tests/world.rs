use proptest::prelude::*;
use solution::Machine;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    version: u64,
    value: String,
}

#[derive(Clone, Debug)]
struct Store {
    entries: BTreeMap<String, Entry>,
    next_version: u64,
}

impl Store {
    fn new(initial: &[(&str, u64)]) -> Self {
        let mut entries = BTreeMap::new();
        let mut next_version = 1_u64;
        for &(name, bal) in initial {
            entries.insert(
                format!("acct:{name}"),
                Entry {
                    version: next_version,
                    value: bal.to_string(),
                },
            );
            next_version += 1;
        }
        Self {
            entries,
            next_version,
        }
    }

    fn get(&self, key: &str) -> String {
        self.entries.get(key).map_or_else(
            || "none".to_owned(),
            |e| format!("val {} {}", e.version, e.value),
        )
    }

    fn cas(&mut self, key: &str, ver: u64, val: &str) -> String {
        if ver == 0 {
            if self.entries.contains_key(key) {
                return "conflict".to_owned();
            }
            let version = self.next_version;
            self.next_version += 1;
            self.entries.insert(
                key.to_owned(),
                Entry {
                    version,
                    value: val.to_owned(),
                },
            );
            return "ok".to_owned();
        }
        if let Some(entry) = self.entries.get_mut(key)
            && entry.version == ver
        {
            entry.version = self.next_version;
            self.next_version += 1;
            entry.value = val.to_owned();
            return "ok".to_owned();
        }
        "conflict".to_owned()
    }

    fn del(&mut self, key: &str, ver: u64) -> String {
        if let Some(entry) = self.entries.get(key)
            && entry.version == ver
        {
            self.entries.remove(key);
            return "ok".to_owned();
        }
        "conflict".to_owned()
    }

    fn balance(&self, name: &str) -> Option<i128> {
        let key = format!("acct:{name}");
        let entry = self.entries.get(&key)?;
        let token = entry.value.split(' ').next()?;
        token.parse::<i128>().ok()
    }

    fn account_value_len(&self, name: &str) -> Option<usize> {
        let key = format!("acct:{name}");
        self.entries.get(&key).map(|e| e.value.len())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TransferSpec {
    id: String,
    from: String,
    to: String,
    amount: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Done,
    Rejected,
}

#[derive(Clone, Debug)]
struct Worker {
    machine: Machine,
    pending_cmd: Option<String>,
    xfer_idx: usize,
    alive: bool,
}

#[derive(Clone, Debug)]
enum ScheduleEvent {
    Step(usize),
    Crash(usize),
    Spawn { xfer_idx: usize },
}

fn check_world(
    initial_balances: &[(&str, u64)],
    transfers: &[TransferSpec],
    events: &[ScheduleEvent],
) -> Result<(), String> {
    let mut store = Store::new(initial_balances);
    let mut workers: Vec<Worker> = Vec::new();
    let mut started: Vec<bool> = vec![false; transfers.len()];
    let mut ever_low: Vec<bool> = vec![false; transfers.len()];
    let mut replies: Vec<Option<Outcome>> = vec![None; transfers.len()];

    let record_low = |store: &Store, started: &[bool], ever_low: &mut [bool]| {
        for (idx, xfer) in transfers.iter().enumerate() {
            if started.get(idx).copied().unwrap_or(false)
                && let Some(bal) = store.balance(&xfer.from)
                && bal < i128::from(xfer.amount)
                && let Some(slot) = ever_low.get_mut(idx)
            {
                *slot = true;
            }
        }
    };

    let check_accounts = |store: &Store| -> Result<(), String> {
        for &(name, _) in initial_balances {
            let bal = store
                .balance(name)
                .ok_or_else(|| format!("R1/R2 missing or invalid account {name}"))?;
            if bal < 0 {
                return Err(format!("R1 overdraft on {name}: {bal}"));
            }
            let len = store
                .account_value_len(name)
                .ok_or_else(|| format!("R6 missing account {name}"))?;
            if len > 200 {
                return Err(format!("R6 account {name} value too long: {len}"));
            }
        }
        Ok(())
    };

    let exec_step = |worker: &mut Worker,
                     store: &mut Store,
                     replies: &mut [Option<Outcome>],
                     ever_low: &[bool],
                     check_fair: bool|
     -> Result<bool, String> {
        if !worker.alive {
            return Ok(false);
        }
        let Some(cmd) = worker.pending_cmd.take() else {
            return Ok(false);
        };
        if let Some(rest) = cmd.strip_prefix("get ") {
            let resp = store.get(rest);
            worker.pending_cmd = Some(worker.machine.answer(&resp));
        } else if let Some(rest) = cmd.strip_prefix("cas ") {
            let mut parts = rest.splitn(3, ' ');
            let key = parts.next().ok_or_else(|| "bad cas key".to_owned())?;
            let ver = parts
                .next()
                .ok_or_else(|| "bad cas ver".to_owned())?
                .parse::<u64>()
                .map_err(|_| "bad cas ver num".to_owned())?;
            let val = parts.next().ok_or_else(|| "bad cas val".to_owned())?;
            let resp = store.cas(key, ver, val);
            worker.pending_cmd = Some(worker.machine.answer(&resp));
        } else if let Some(rest) = cmd.strip_prefix("del ") {
            let mut parts = rest.splitn(2, ' ');
            let key = parts.next().ok_or_else(|| "bad del key".to_owned())?;
            let ver = parts
                .next()
                .ok_or_else(|| "bad del ver".to_owned())?
                .parse::<u64>()
                .map_err(|_| "bad del ver num".to_owned())?;
            let resp = store.del(key, ver);
            worker.pending_cmd = Some(worker.machine.answer(&resp));
        } else if cmd == "reply done" || cmd == "reply rejected" {
            let outcome = if cmd == "reply done" {
                Outcome::Done
            } else {
                Outcome::Rejected
            };
            if let Some(slot) = replies.get_mut(worker.xfer_idx) {
                match *slot {
                    Some(prev) if prev != outcome => {
                        return Err(format!("R3 conflicting replies for {}", worker.xfer_idx));
                    }
                    Some(_) => {}
                    None => {
                        if check_fair
                            && outcome == Outcome::Rejected
                            && !ever_low.get(worker.xfer_idx).copied().unwrap_or(false)
                        {
                            return Err(format!("R4 unfair rejection for {}", worker.xfer_idx));
                        }
                        *slot = Some(outcome);
                    }
                }
            }
            worker.alive = false;
            return Ok(true);
        } else {
            return Err(format!("unknown command: {cmd}"));
        }
        Ok(false)
    };

    for event in events {
        match *event {
            ScheduleEvent::Spawn { xfer_idx } => {
                if let Some(xfer) = transfers.get(xfer_idx) {
                    if let Some(flag) = started.get_mut(xfer_idx) {
                        *flag = true;
                    }
                    record_low(&store, &started, &mut ever_low);
                    let mut machine = Machine::new();
                    let begin = format!(
                        "begin {} {} {} {}",
                        xfer.id, xfer.from, xfer.to, xfer.amount
                    );
                    let first_cmd = machine.answer(&begin);
                    workers.push(Worker {
                        machine,
                        pending_cmd: Some(first_cmd),
                        xfer_idx,
                        alive: true,
                    });
                }
            }
            ScheduleEvent::Crash(worker_idx) => {
                if let Some(worker) = workers.get_mut(worker_idx) {
                    worker.alive = false;
                }
            }
            ScheduleEvent::Step(worker_idx) => {
                if let Some(worker) = workers.get_mut(worker_idx) {
                    let _ = exec_step(worker, &mut store, &mut replies, &ever_low, true)?;
                    check_accounts(&store)?;
                    record_low(&store, &started, &mut ever_low);
                }
            }
        }
    }

    for (idx, xfer) in transfers.iter().enumerate() {
        if started.get(idx).copied().unwrap_or(false)
            && replies.get(idx).copied().flatten().is_none()
        {
            let mut machine = Machine::new();
            let begin = format!(
                "begin {} {} {} {}",
                xfer.id, xfer.from, xfer.to, xfer.amount
            );
            let first_cmd = machine.answer(&begin);
            let mut worker = Worker {
                machine,
                pending_cmd: Some(first_cmd),
                xfer_idx: idx,
                alive: true,
            };
            let mut steps = 0_usize;
            while worker.alive {
                if steps >= 200 {
                    return Err(format!(
                        "R5 worker did not finish in 200 steps for {}",
                        xfer.id
                    ));
                }
                let _ = exec_step(&mut worker, &mut store, &mut replies, &ever_low, true)?;
                check_accounts(&store)?;
                record_low(&store, &started, &mut ever_low);
                steps += 1;
            }
        }
    }

    let mut expected: BTreeMap<&str, i128> = BTreeMap::new();
    for &(name, bal) in initial_balances {
        expected.insert(name, i128::from(bal));
    }
    for (idx, xfer) in transfers.iter().enumerate() {
        if replies.get(idx).copied().flatten() == Some(Outcome::Done) {
            if let Some(bal) = expected.get_mut(xfer.from.as_str()) {
                *bal -= i128::from(xfer.amount);
            }
            if let Some(bal) = expected.get_mut(xfer.to.as_str()) {
                *bal += i128::from(xfer.amount);
            }
        }
    }
    for &(name, _) in initial_balances {
        let actual = store
            .balance(name)
            .ok_or_else(|| format!("R2 missing account {name}"))?;
        let exp = expected.get(name).copied().unwrap_or(0);
        if actual != exp {
            return Err(format!(
                "R2 balance mismatch on {name}: got {actual}, expected {exp}"
            ));
        }
    }

    Ok(())
}

fn event_strategy(num_xfers: usize) -> impl Strategy<Value = Vec<ScheduleEvent>> {
    let event = prop_oneof![
        (0..num_xfers).prop_map(|xfer_idx| ScheduleEvent::Spawn { xfer_idx }),
        (0..12_usize).prop_map(ScheduleEvent::Step),
        (0..12_usize).prop_map(ScheduleEvent::Crash),
    ];
    prop::collection::vec(event, 1..80)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn random_schedules_preserve_all_rules(
        b0 in 0_u64..300,
        b1 in 0_u64..300,
        b2 in 0_u64..300,
        a0 in 1_u64..150,
        a1 in 1_u64..150,
        a2 in 1_u64..150,
        a3 in 1_u64..150,
        events in event_strategy(4),
    ) {
        let initial = [("A", b0), ("B", b1), ("C", b2)];
        let transfers = [
            TransferSpec {
                id: "t0".to_owned(),
                from: "A".to_owned(),
                to: "B".to_owned(),
                amount: a0,
            },
            TransferSpec {
                id: "t1".to_owned(),
                from: "B".to_owned(),
                to: "C".to_owned(),
                amount: a1,
            },
            TransferSpec {
                id: "t2".to_owned(),
                from: "C".to_owned(),
                to: "A".to_owned(),
                amount: a2,
            },
            TransferSpec {
                id: "t3".to_owned(),
                from: "A".to_owned(),
                to: "C".to_owned(),
                amount: a3,
            },
        ];
        prop_assert_eq!(check_world(&initial, &transfers, &events), Ok(()));
    }
}

#[test]
fn sequential_transfer_and_rejection() {
    let initial = [("A", 100), ("B", 50)];
    let transfers = [
        TransferSpec {
            id: "t1".to_owned(),
            from: "A".to_owned(),
            to: "B".to_owned(),
            amount: 40,
        },
        TransferSpec {
            id: "t2".to_owned(),
            from: "A".to_owned(),
            to: "B".to_owned(),
            amount: 80,
        },
    ];
    let events = [
        ScheduleEvent::Spawn { xfer_idx: 0 },
        ScheduleEvent::Spawn { xfer_idx: 1 },
    ];
    assert_eq!(check_world(&initial, &transfers, &events), Ok(()));
}
