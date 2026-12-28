use proptest::prelude::*;
use solution::Machine;
use std::collections::HashMap;

#[derive(Clone, Debug)]
struct NetMsg {
    from: u8,
    to: u8,
    payload: String,
}

#[derive(Clone, Debug)]
struct NodeState {
    machine: Machine,
    persisted: String,
    up: bool,
    current_committed: Vec<String>,
    all_runs: Vec<Vec<String>>,
}

struct World {
    n: u8,
    nodes: Vec<NodeState>,
    network: Vec<NetMsg>,
    accepted: HashMap<String, usize>,
}

impl World {
    fn new(n: u8) -> Self {
        let mut nodes = Vec::with_capacity(usize::from(n));
        for id in 1..=n {
            let mut machine = Machine::new();
            let resp = machine.answer(&format!("start {id} {n} -"));
            assert_eq!(resp, "-");
            nodes.push(NodeState {
                machine,
                persisted: "-".to_owned(),
                up: true,
                current_committed: Vec::new(),
                all_runs: Vec::new(),
            });
        }
        Self {
            n,
            nodes,
            network: Vec::new(),
            accepted: HashMap::new(),
        }
    }

    fn apply_request(
        &mut self,
        node_id: u8,
        req: &str,
        is_propose: bool,
        proposed_val: Option<&str>,
        crash_after: Option<usize>,
    ) -> bool {
        let idx = usize::from(node_id - 1);
        let Some(node) = self.nodes.get_mut(idx) else {
            return false;
        };
        if !node.up {
            return false;
        }
        let line = node.machine.answer(req);
        let actions: Vec<&str> = if line == "-" {
            Vec::new()
        } else {
            line.split(';').collect()
        };

        let mut accept_count = 0_usize;
        let mut refuse_count = 0_usize;
        for a in &actions {
            if *a == "accept" {
                accept_count += 1;
            } else if *a == "refuse" {
                refuse_count += 1;
            }
        }
        if is_propose {
            assert_eq!(
                accept_count + refuse_count,
                1,
                "R4 violated on propose: {req} -> {line}"
            );
        } else {
            assert_eq!(
                accept_count + refuse_count,
                0,
                "R4 violated on non-propose: {req} -> {line}"
            );
        }

        let mut accepted_here = false;
        let limit = crash_after.map_or(actions.len(), |c| c.min(actions.len()));
        for action in actions.iter().take(limit) {
            if *action == "accept" {
                accepted_here = true;
                if let Some(v) = proposed_val {
                    *self.accepted.entry(v.to_owned()).or_insert(0) += 1;
                }
            } else if *action == "refuse" {
                accepted_here = false;
            } else if let Some(blob) = action.strip_prefix("persist ") {
                if let Some(n) = self.nodes.get_mut(idx) {
                    n.persisted = blob.to_owned();
                }
            } else if let Some(val) = action.strip_prefix("commit ") {
                if let Some(n) = self.nodes.get_mut(idx) {
                    n.current_committed.push(val.to_owned());
                }
            } else if let Some(rest) = action.strip_prefix("send ") {
                let mut parts = rest.splitn(2, ' ');
                if let (Some(to_s), Some(payload)) = (parts.next(), parts.next())
                    && let Ok(to) = to_s.parse::<u8>()
                {
                    self.network.push(NetMsg {
                        from: node_id,
                        to,
                        payload: payload.to_owned(),
                    });
                }
            } else {
                assert_eq!(*action, "", "unknown action: {action}");
            }
        }

        if crash_after.is_some() {
            self.crash(node_id);
        }

        self.check_r1_agreement();
        self.check_r2_honest();
        accepted_here
    }

    fn crash(&mut self, node_id: u8) {
        let idx = usize::from(node_id - 1);
        if let Some(node) = self.nodes.get_mut(idx)
            && node.up
        {
            node.up = false;
            let run = std::mem::take(&mut node.current_committed);
            node.all_runs.push(run);
        }
    }

    fn restart(&mut self, node_id: u8) {
        let idx = usize::from(node_id - 1);
        if let Some(node) = self.nodes.get_mut(idx)
            && !node.up
        {
            let mut m = Machine::new();
            let resp = m.answer(&format!("start {node_id} {} {}", self.n, node.persisted));
            assert_eq!(resp, "-");
            node.machine = m;
            node.up = true;
            node.current_committed.clear();
        }
    }

    fn check_r1_agreement(&self) {
        let mut lists: Vec<&[String]> = Vec::new();
        for node in &self.nodes {
            lists.push(&node.current_committed);
            for run in &node.all_runs {
                lists.push(run);
            }
        }
        for (i, a) in lists.iter().enumerate() {
            for b in lists.iter().skip(i + 1) {
                let min_len = a.len().min(b.len());
                assert_eq!(
                    a.get(..min_len),
                    b.get(..min_len),
                    "R1 Agreement violated: {a:?} vs {b:?}"
                );
            }
        }
    }

    fn check_r2_honest(&self) {
        for node in &self.nodes {
            let mut counts: HashMap<&str, usize> = HashMap::new();
            for v in &node.current_committed {
                *counts.entry(v.as_str()).or_insert(0) += 1;
            }
            for (v, c) in counts {
                let acc = self.accepted.get(v).copied().unwrap_or(0);
                assert!(
                    c <= acc,
                    "R2 Honest values violated: {v} committed {c} times, accepted {acc} times"
                );
            }
        }
    }

    fn deliver_all_round(&mut self) {
        let mut guard = 0_usize;
        while !self.network.is_empty() && guard < 200 {
            guard += 1;
            let batch = std::mem::take(&mut self.network);
            for msg in batch {
                let req = format!("recv {} {}", msg.from, msg.payload);
                self.apply_request(msg.to, &req, false, None, None);
            }
        }
        for id in 1..=self.n {
            self.apply_request(id, "beat", false, None, None);
        }
    }

    fn try_propose_all(&mut self, value: &str) -> bool {
        for id in 1..=self.n {
            let req = format!("propose {value}");
            if self.apply_request(id, &req, true, Some(value), None) {
                return true;
            }
        }
        false
    }

    fn check_r3_progress(&mut self, value: &str) {
        let mut rounds = 0_usize;
        let mut accepted = false;
        let mut timeout_node = 1_u8;
        while rounds < 30 {
            rounds += 1;
            self.deliver_all_round();
            if !accepted {
                accepted = self.try_propose_all(value);
                if !accepted {
                    self.apply_request(timeout_node, "timeout", false, None, None);
                    timeout_node = if timeout_node >= self.n {
                        1
                    } else {
                        timeout_node + 1
                    };
                }
            }
            if accepted {
                let all_committed = self
                    .nodes
                    .iter()
                    .filter(|n| n.up)
                    .all(|n| n.current_committed.iter().any(|v| v == value));
                if all_committed {
                    return;
                }
            }
        }
        let ok = false;
        assert!(
            ok,
            "R3 Progress violated: {value} not committed in 30 rounds (accepted={accepted})"
        );
    }
}

#[derive(Clone, Debug)]
enum Step {
    Timeout(u8),
    Beat(u8),
    Propose(u8),
    Deliver(usize, bool),
    Drop(usize),
    Crash(u8),
    Restart(u8),
    CrashDuringBeat(u8, usize),
}

fn step_strategy(n: u8) -> impl Strategy<Value = Step> {
    prop_oneof![
        3 => (1..=n).prop_map(Step::Timeout),
        3 => (1..=n).prop_map(Step::Beat),
        3 => (1..=n).prop_map(Step::Propose),
        5 => (any::<usize>(), any::<bool>()).prop_map(|(i, dup)| Step::Deliver(i, dup)),
        2 => any::<usize>().prop_map(Step::Drop),
        1 => (1..=n).prop_map(Step::Crash),
        2 => (1..=n).prop_map(Step::Restart),
        1 => (1..=n, 0..4_usize).prop_map(|(id, k)| Step::CrashDuringBeat(id, k)),
    ]
}

fn run_schedule(n: u8, steps: Vec<Step>) {
    let mut world = World::new(n);
    let mut seq = 0_u64;
    for step in steps {
        match step {
            Step::Timeout(id) => {
                world.apply_request(id, "timeout", false, None, None);
            }
            Step::Beat(id) => {
                world.apply_request(id, "beat", false, None, None);
            }
            Step::Propose(id) => {
                seq += 1;
                let val = format!("v{seq}");
                world.apply_request(id, &format!("propose {val}"), true, Some(&val), None);
            }
            Step::Deliver(i, dup) => {
                if !world.network.is_empty() {
                    let idx = i % world.network.len();
                    let msg = if dup {
                        world.network.get(idx).cloned()
                    } else {
                        Some(world.network.swap_remove(idx))
                    };
                    if let Some(m) = msg {
                        let req = format!("recv {} {}", m.from, m.payload);
                        world.apply_request(m.to, &req, false, None, None);
                    }
                }
            }
            Step::Drop(i) => {
                if !world.network.is_empty() {
                    let idx = i % world.network.len();
                    world.network.swap_remove(idx);
                }
            }
            Step::Crash(id) => world.crash(id),
            Step::Restart(id) => world.restart(id),
            Step::CrashDuringBeat(id, k) => {
                world.apply_request(id, "beat", false, None, Some(k));
            }
        }
    }
    let majority = usize::from(n / 2 + 1);
    for id in 1..=n {
        if world.nodes.iter().filter(|node| node.up).count() >= majority {
            break;
        }
        world.restart(id);
    }
    world.check_r3_progress("final1");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn random_schedules_n3(steps in proptest::collection::vec(step_strategy(3), 1..60)) {
        run_schedule(3, steps);
    }

    #[test]
    fn random_schedules_n5(steps in proptest::collection::vec(step_strategy(5), 1..60)) {
        run_schedule(5, steps);
    }
}
