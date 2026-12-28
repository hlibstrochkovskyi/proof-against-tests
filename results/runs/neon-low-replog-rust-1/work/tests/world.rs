use std::collections::{BTreeMap, BTreeSet};

use proptest::prelude::*;
use solution::Machine;

#[derive(Clone, Debug)]
struct Envelope {
    from: u8,
    to: u8,
    payload: String,
}

#[derive(Clone, Debug)]
enum ParsedAction {
    Send(u8, String),
    Persist(String),
    Commit(String),
    Accept,
    Refuse,
}

fn is_valid_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b':' | b',' | b'.' | b'=' | b'/' | b'+' | b'-')
}

fn is_valid_blob_or_payload(s: &str) -> bool {
    !s.is_empty() && s.len() <= 100_000 && s.bytes().all(is_valid_token_char)
}

fn parse_actions(line: &str, me: u8, n: u8) -> Result<Vec<ParsedAction>, String> {
    if line == "-" {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for part in line.split(';') {
        let mut tokens = part.split(' ');
        let Some(kind) = tokens.next() else {
            return Err(format!("empty action in {line}"));
        };
        match kind {
            "send" => {
                let to = tokens
                    .next()
                    .and_then(|t| t.parse::<u8>().ok())
                    .ok_or_else(|| format!("bad send target in {part}"))?;
                let payload = tokens
                    .next()
                    .ok_or_else(|| format!("missing payload in {part}"))?;
                if tokens.next().is_some() {
                    return Err(format!("extra tokens in {part}"));
                }
                if to < 1 || to > n || to == me {
                    return Err(format!("invalid send target {to} from {me}"));
                }
                if !is_valid_blob_or_payload(payload) {
                    return Err(format!("invalid payload {payload}"));
                }
                out.push(ParsedAction::Send(to, payload.to_owned()));
            }
            "persist" => {
                let blob = tokens
                    .next()
                    .ok_or_else(|| format!("missing blob in {part}"))?;
                if tokens.next().is_some() {
                    return Err(format!("extra tokens in {part}"));
                }
                if !is_valid_blob_or_payload(blob) {
                    return Err(format!("invalid blob {blob}"));
                }
                out.push(ParsedAction::Persist(blob.to_owned()));
            }
            "commit" => {
                let val = tokens
                    .next()
                    .ok_or_else(|| format!("missing commit value in {part}"))?;
                if tokens.next().is_some() {
                    return Err(format!("extra tokens in {part}"));
                }
                out.push(ParsedAction::Commit(val.to_owned()));
            }
            "accept" => {
                if tokens.next().is_some() {
                    return Err(format!("extra tokens in {part}"));
                }
                out.push(ParsedAction::Accept);
            }
            "refuse" => {
                if tokens.next().is_some() {
                    return Err(format!("extra tokens in {part}"));
                }
                out.push(ParsedAction::Refuse);
            }
            _ => return Err(format!("unknown action {part}")),
        }
    }
    Ok(out)
}

trait NodeImpl {
    fn new_node() -> Self;
    fn answer(&mut self, line: &str) -> String;
}

impl NodeImpl for Machine {
    fn new_node() -> Self {
        Self::new()
    }

    fn answer(&mut self, line: &str) -> String {
        Self::answer(self, line)
    }
}

struct NodeState<M> {
    machine: Option<M>,
    persisted: String,
    commits: Vec<String>,
    proposed_values: BTreeSet<String>,
}

struct World<M> {
    n: u8,
    nodes: Vec<NodeState<M>>,
    past_commits: Vec<Vec<String>>,
    network: Vec<Envelope>,
    accepted_counts: BTreeMap<String, usize>,
    r4_violation: Option<String>,
}

impl<M: NodeImpl> World<M> {
    fn new(n: u8) -> Self {
        let mut nodes = Vec::with_capacity(usize::from(n));
        for _ in 0..n {
            nodes.push(NodeState {
                machine: None,
                persisted: "-".to_owned(),
                commits: Vec::new(),
                proposed_values: BTreeSet::new(),
            });
        }
        let mut world = Self {
            n,
            nodes,
            past_commits: Vec::new(),
            network: Vec::new(),
            accepted_counts: BTreeMap::new(),
            r4_violation: None,
        };
        for id in 1..=n {
            world.start_node(id);
        }
        world
    }

    fn idx(id: u8) -> usize {
        usize::from(id - 1)
    }

    fn is_up(&self, id: u8) -> bool {
        self.nodes[Self::idx(id)].machine.is_some()
    }

    fn start_node(&mut self, id: u8) {
        let idx = Self::idx(id);
        if self.nodes[idx].machine.is_some() {
            return;
        }
        let mut m = M::new_node();
        let blob = self.nodes[idx].persisted.clone();
        let req = format!("start {id} {} {blob}", self.n);
        let resp = m.answer(&req);
        self.nodes[idx].machine = Some(m);
        self.nodes[idx].commits.clear();
        self.apply_response(id, false, None, &resp, None);
    }

    fn crash_node(&mut self, id: u8) {
        let idx = Self::idx(id);
        if self.nodes[idx].machine.is_some() {
            self.nodes[idx].machine = None;
            let commits = std::mem::take(&mut self.nodes[idx].commits);
            self.past_commits.push(commits);
        }
    }

    fn send_request(
        &mut self,
        id: u8,
        line: &str,
        is_propose: bool,
        proposed_val: Option<&str>,
        crash_after: Option<usize>,
    ) -> bool {
        let idx = Self::idx(id);
        let Some(machine) = &mut self.nodes[idx].machine else {
            return false;
        };
        let resp = machine.answer(line);
        self.apply_response(id, is_propose, proposed_val, &resp, crash_after)
    }

    fn apply_response(
        &mut self,
        id: u8,
        is_propose: bool,
        proposed_val: Option<&str>,
        resp: &str,
        crash_after: Option<usize>,
    ) -> bool {
        let actions = match parse_actions(resp, id, self.n) {
            Ok(a) => a,
            Err(e) => {
                self.r4_violation = Some(e);
                return false;
            }
        };

        let answer_count = actions
            .iter()
            .filter(|a| matches!(a, ParsedAction::Accept | ParsedAction::Refuse))
            .count();

        if is_propose {
            if answer_count != 1 {
                self.r4_violation = Some(format!("propose got {answer_count} answers: {resp}"));
            }
        } else if answer_count != 0 {
            self.r4_violation = Some(format!("non-propose got {answer_count} answers: {resp}"));
        }

        let limit = crash_after.unwrap_or(actions.len()).min(actions.len());
        let mut accepted = false;
        let idx = Self::idx(id);

        for action in actions.into_iter().take(limit) {
            match action {
                ParsedAction::Send(to, payload) => {
                    if self.network.len() < 4096 {
                        self.network.push(Envelope {
                            from: id,
                            to,
                            payload,
                        });
                    }
                }
                ParsedAction::Persist(blob) => {
                    self.nodes[idx].persisted = blob;
                }
                ParsedAction::Commit(val) => {
                    self.nodes[idx].commits.push(val);
                }
                ParsedAction::Accept => {
                    accepted = true;
                    if let Some(val) = proposed_val {
                        *self.accepted_counts.entry(val.to_owned()).or_insert(0) += 1;
                    }
                }
                ParsedAction::Refuse => {}
            }
        }

        if crash_after.is_some() {
            self.crash_node(id);
        }

        accepted
    }

    fn step_event(&mut self, event: &Event) {
        match event {
            Event::Timeout { node, crash_after } => {
                let id = (*node % self.n) + 1;
                self.send_request(id, "timeout", false, None, *crash_after);
            }
            Event::Beat { node, crash_after } => {
                let id = (*node % self.n) + 1;
                self.send_request(id, "beat", false, None, *crash_after);
            }
            Event::Propose {
                node,
                val_id,
                crash_after,
            } => {
                let id = (*node % self.n) + 1;
                let val = format!("v{val_id}");
                let idx = Self::idx(id);
                if self.nodes[idx].machine.is_none()
                    || self.nodes[idx].proposed_values.contains(&val)
                {
                    return;
                }
                self.nodes[idx].proposed_values.insert(val.clone());
                let req = format!("propose {val}");
                self.send_request(id, &req, true, Some(&val), *crash_after);
            }
            Event::Deliver {
                msg_idx,
                duplicate,
                crash_after,
            } => {
                if self.network.is_empty() {
                    return;
                }
                let pos = *msg_idx % self.network.len();
                let env = if *duplicate {
                    self.network[pos].clone()
                } else {
                    self.network.swap_remove(pos)
                };
                let req = format!("recv {} {}", env.from, env.payload);
                self.send_request(env.to, &req, false, None, *crash_after);
            }
            Event::Drop { msg_idx } => {
                if !self.network.is_empty() {
                    let pos = *msg_idx % self.network.len();
                    self.network.swap_remove(pos);
                }
            }
            Event::Crash { node } => {
                let id = (*node % self.n) + 1;
                self.crash_node(id);
            }
            Event::Restart { node } => {
                let id = (*node % self.n) + 1;
                self.start_node(id);
            }
        }
    }

    fn all_commit_lists(&self) -> Vec<&[String]> {
        let mut lists: Vec<&[String]> = self.past_commits.iter().map(Vec::as_slice).collect();
        for node in &self.nodes {
            lists.push(node.commits.as_slice());
        }
        lists
    }

    fn check_r1_agreement(&self) -> Result<(), String> {
        let lists = self.all_commit_lists();
        for i in 0..lists.len() {
            for j in (i + 1)..lists.len() {
                let a = lists[i];
                let b = lists[j];
                let min_len = a.len().min(b.len());
                if a[..min_len] != b[..min_len] {
                    return Err(format!("R1 disagreement: {a:?} vs {b:?}"));
                }
            }
        }
        Ok(())
    }

    fn check_r2_honest_values(&self) -> Result<(), String> {
        for list in self.all_commit_lists() {
            let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
            for val in list {
                *counts.entry(val.as_str()).or_insert(0) += 1;
            }
            for (val, count) in counts {
                let accepted = self.accepted_counts.get(val).copied().unwrap_or(0);
                if count > accepted {
                    return Err(format!(
                        "R2 dishonest value {val}: committed {count} times, accepted {accepted} times"
                    ));
                }
            }
        }
        Ok(())
    }

    fn check_r4_one_answer(&self) -> Result<(), String> {
        if let Some(err) = &self.r4_violation {
            return Err(format!("R4 violation: {err}"));
        }
        Ok(())
    }

    fn run_clean_round(&mut self) {
        let mut steps = 0usize;
        while !self.network.is_empty() && steps < 64 {
            steps += 1;
            let batch = std::mem::take(&mut self.network);
            for env in batch {
                if self.is_up(env.to) {
                    let req = format!("recv {} {}", env.from, env.payload);
                    self.send_request(env.to, &req, false, None, None);
                }
            }
        }
        for id in 1..=self.n {
            if self.is_up(id) {
                self.send_request(id, "beat", false, None, None);
            }
        }
    }

    fn check_r3_progress(&mut self, value: &str) -> Result<(), String> {
        let quorum = usize::from(self.n) / 2 + 1;
        let mut up_count = (1..=self.n).filter(|&id| self.is_up(id)).count();
        for id in 1..=self.n {
            if up_count >= quorum {
                break;
            }
            if !self.is_up(id) {
                self.start_node(id);
                up_count += 1;
            }
        }

        let running: Vec<u8> = (1..=self.n).filter(|&id| self.is_up(id)).collect();
        let mut accepted_val: Option<String> = None;
        let mut timeout_cursor = 0usize;

        for round in 0..30 {
            self.run_clean_round();

            if let Some(ref val) = accepted_val {
                let all_committed = running
                    .iter()
                    .all(|&id| self.nodes[Self::idx(id)].commits.iter().any(|v| v == val));
                if all_committed {
                    return Ok(());
                }
                continue;
            }

            let candidate_val = format!("{value}{round}");
            for &id in &running {
                let idx = Self::idx(id);
                if !self.nodes[idx].proposed_values.contains(&candidate_val) {
                    self.nodes[idx]
                        .proposed_values
                        .insert(candidate_val.clone());
                    let req = format!("propose {candidate_val}");
                    if self.send_request(id, &req, true, Some(&candidate_val), None) {
                        accepted_val = Some(candidate_val);
                        break;
                    }
                }
            }

            if accepted_val.is_none() {
                let target = running[timeout_cursor % running.len()];
                timeout_cursor += 1;
                self.send_request(target, "timeout", false, None, None);
            }
        }

        Err(format!(
            "R3 progress failed for {value}: accepted={accepted_val:?}"
        ))
    }
}

#[derive(Clone, Debug)]
enum Event {
    Timeout {
        node: u8,
        crash_after: Option<usize>,
    },
    Beat {
        node: u8,
        crash_after: Option<usize>,
    },
    Propose {
        node: u8,
        val_id: u8,
        crash_after: Option<usize>,
    },
    Deliver {
        msg_idx: usize,
        duplicate: bool,
        crash_after: Option<usize>,
    },
    Drop {
        msg_idx: usize,
    },
    Crash {
        node: u8,
    },
    Restart {
        node: u8,
    },
}

fn crash_after_strategy() -> impl Strategy<Value = Option<usize>> {
    prop_oneof![
        8 => Just(None),
        2 => (0usize..4).prop_map(Some),
    ]
}

fn event_strategy() -> impl Strategy<Value = Event> {
    prop_oneof![
        3 => (0u8..5, crash_after_strategy()).prop_map(|(node, crash_after)| Event::Timeout { node, crash_after }),
        3 => (0u8..5, crash_after_strategy()).prop_map(|(node, crash_after)| Event::Beat { node, crash_after }),
        4 => (0u8..5, 0u8..12, crash_after_strategy()).prop_map(|(node, val_id, crash_after)| Event::Propose { node, val_id, crash_after }),
        10 => (0usize..32, any::<bool>(), crash_after_strategy()).prop_map(|(msg_idx, duplicate, crash_after)| Event::Deliver { msg_idx, duplicate, crash_after }),
        2 => (0usize..32).prop_map(|msg_idx| Event::Drop { msg_idx }),
        2 => (0u8..5).prop_map(|node| Event::Crash { node }),
        3 => (0u8..5).prop_map(|node| Event::Restart { node }),
    ]
}

fn cluster_size_strategy() -> impl Strategy<Value = u8> {
    prop_oneof![Just(3u8), Just(5u8)]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn random_schedule_preserves_r1_r2_r4(
        n in cluster_size_strategy(),
        events in prop::collection::vec(event_strategy(), 0..80),
    ) {
        let mut world = World::<Machine>::new(n);
        for event in &events {
            world.step_event(event);
            prop_assert_eq!(world.check_r1_agreement(), Ok(()));
            prop_assert_eq!(world.check_r2_honest_values(), Ok(()));
            prop_assert_eq!(world.check_r4_one_answer(), Ok(()));
        }
    }

    #[test]
    fn random_schedule_then_r3_progress(
        n in cluster_size_strategy(),
        events in prop::collection::vec(event_strategy(), 0..50),
    ) {
        let mut world = World::<Machine>::new(n);
        for event in &events {
            world.step_event(event);
        }
        prop_assert_eq!(world.check_r3_progress("f"), Ok(()));
        prop_assert_eq!(world.check_r1_agreement(), Ok(()));
        prop_assert_eq!(world.check_r2_honest_values(), Ok(()));
        prop_assert_eq!(world.check_r4_one_answer(), Ok(()));
    }
}

struct BuggyR1Node {
    me: u8,
}

impl NodeImpl for BuggyR1Node {
    fn new_node() -> Self {
        Self { me: 1 }
    }

    fn answer(&mut self, line: &str) -> String {
        if let Some(rest) = line.strip_prefix("start ") {
            if let Some(id_str) = rest.split(' ').next() {
                self.me = id_str.parse().unwrap_or(1);
            }
            return "-".to_owned();
        }
        if let Some(val) = line.strip_prefix("propose ") {
            return format!("accept;commit {val}");
        }
        "-".to_owned()
    }
}

struct BuggyR2Node;

impl NodeImpl for BuggyR2Node {
    fn new_node() -> Self {
        Self
    }

    fn answer(&mut self, line: &str) -> String {
        if line == "beat" {
            return "commit ghost".to_owned();
        }
        if line.starts_with("propose ") {
            return "refuse".to_owned();
        }
        "-".to_owned()
    }
}

struct BuggyR3Node;

impl NodeImpl for BuggyR3Node {
    fn new_node() -> Self {
        Self
    }

    fn answer(&mut self, line: &str) -> String {
        if line.starts_with("propose ") {
            return "refuse".to_owned();
        }
        "-".to_owned()
    }
}

struct BuggyR4Node;

impl NodeImpl for BuggyR4Node {
    fn new_node() -> Self {
        Self
    }

    fn answer(&mut self, line: &str) -> String {
        if line.starts_with("propose ") {
            return "accept;refuse".to_owned();
        }
        "-".to_owned()
    }
}

#[test]
fn check_r1_catches_planted_disagreement() {
    let mut world = World::<BuggyR1Node>::new(3);
    world.step_event(&Event::Propose {
        node: 0,
        val_id: 1,
        crash_after: None,
    });
    world.step_event(&Event::Propose {
        node: 1,
        val_id: 2,
        crash_after: None,
    });
    assert!(world.check_r1_agreement().is_err());
}

#[test]
fn check_r2_catches_planted_unaccepted_commit() {
    let mut world = World::<BuggyR2Node>::new(3);
    world.step_event(&Event::Beat {
        node: 0,
        crash_after: None,
    });
    assert!(world.check_r2_honest_values().is_err());
}

#[test]
fn check_r3_catches_planted_no_progress() {
    let mut world = World::<BuggyR3Node>::new(3);
    assert!(world.check_r3_progress("live1").is_err());
}

#[test]
fn check_r4_catches_planted_double_answer() {
    let mut world = World::<BuggyR4Node>::new(3);
    world.step_event(&Event::Propose {
        node: 0,
        val_id: 1,
        crash_after: None,
    });
    assert!(world.check_r4_one_answer().is_err());
}
