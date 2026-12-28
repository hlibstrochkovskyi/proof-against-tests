#[cfg(test)]
mod world {
    use proptest::prelude::*;
    use solution::Machine;
    use std::collections::{BTreeMap, BTreeSet};

    const VALUES: [&str; 4] = ["a", "b", "c", "d1"];
    const ROUNDS: usize = 30;
    const NET_CAP: usize = 300;
    const BLOB_CAP: usize = 100_000;

    #[derive(Clone, Copy, Debug)]
    enum Step {
        Propose { node: u8, value: u8, cut: u8 },
        Timeout { node: u8, cut: u8 },
        Beat { node: u8, cut: u8 },
        Deliver { index: u8, cut: u8 },
        Drop { index: u8 },
        Duplicate { index: u8 },
        Crash { node: u8 },
        Restart { node: u8, cut: u8 },
    }

    fn steps() -> impl Strategy<Value = Vec<Step>> {
        let step = prop_oneof![
            2 => (0u8..5, 0u8..4, 0u8..12).prop_map(|(node, value, cut)| Step::Propose { node, value, cut }),
            2 => (0u8..5, 0u8..12).prop_map(|(node, cut)| Step::Timeout { node, cut }),
            2 => (0u8..5, 0u8..12).prop_map(|(node, cut)| Step::Beat { node, cut }),
            6 => (0u8..64, 0u8..12).prop_map(|(index, cut)| Step::Deliver { index, cut }),
            1 => (0u8..64).prop_map(|index| Step::Drop { index }),
            1 => (0u8..64).prop_map(|index| Step::Duplicate { index }),
            1 => (0u8..5).prop_map(|node| Step::Crash { node }),
            2 => (0u8..5, 0u8..12).prop_map(|(node, cut)| Step::Restart { node, cut }),
        ];
        prop::collection::vec(step, 0..200)
    }

    fn cluster_size() -> impl Strategy<Value = u8> {
        prop_oneof![Just(3u8), Just(5u8)]
    }

    fn slot(id: u8) -> usize {
        usize::from(id) - 1
    }

    fn allowed(c: char) -> bool {
        c.is_ascii_alphanumeric() || "_:,.=/+-".contains(c)
    }

    fn text_ok(text: &str) -> bool {
        !text.is_empty() && text.chars().all(allowed)
    }

    fn value_ok(text: &str) -> bool {
        (1..=6).contains(&text.len()) && text.chars().all(|c| c.is_ascii_alphanumeric())
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Act {
        Accept,
        Refuse,
        Persist(String),
        Send(u8, String),
        Commit(String),
    }

    fn parse_actions(output: &str, from: u8, n: u8) -> Vec<Act> {
        if output == "-" {
            return Vec::new();
        }
        output
            .split(';')
            .map(|action| {
                let words: Vec<&str> = action.split(' ').collect();
                match words.as_slice() {
                    ["accept"] => Act::Accept,
                    ["refuse"] => Act::Refuse,
                    ["persist", blob] => {
                        assert!(text_ok(blob) && blob.len() <= BLOB_CAP, "bad blob {blob}");
                        Act::Persist((*blob).to_owned())
                    }
                    ["send", to, payload] => {
                        let to: u8 = to.parse().expect("send target");
                        assert!(
                            (1..=n).contains(&to) && to != from,
                            "bad target in {action}"
                        );
                        assert!(text_ok(payload), "bad payload in {action}");
                        Act::Send(to, (*payload).to_owned())
                    }
                    ["commit", value] => {
                        assert!(value_ok(value), "bad value in {action}");
                        Act::Commit((*value).to_owned())
                    }
                    _ => panic!("unknown action {action:?} in output {output:?}"),
                }
            })
            .collect()
    }

    struct Cluster {
        n: u8,
        machines: Vec<Option<Machine>>,
        durable: Vec<String>,
        incarnation: Vec<Vec<String>>,
        net: Vec<(u8, u8, String)>,
        canonical: Vec<String>,
        committed: BTreeMap<String, usize>,
        accepts: BTreeMap<String, usize>,
        proposed: BTreeSet<(u8, String)>,
    }

    impl Cluster {
        fn new(n: u8) -> Self {
            let size = usize::from(n);
            let mut cluster = Self {
                n,
                machines: (0..size).map(|_| None).collect(),
                durable: vec!["-".to_owned(); size],
                incarnation: vec![Vec::new(); size],
                net: Vec::new(),
                canonical: Vec::new(),
                committed: BTreeMap::new(),
                accepts: BTreeMap::new(),
                proposed: BTreeSet::new(),
            };
            for id in 1..=n {
                cluster.restart(id, usize::MAX);
            }
            cluster
        }

        fn pick(&self, raw: u8) -> u8 {
            raw % self.n + 1
        }

        fn running(&self, id: u8) -> bool {
            self.machines[slot(id)].is_some()
        }

        fn apply(&mut self, step: Step) {
            match step {
                Step::Propose { node, value, cut } => {
                    let id = self.pick(node);
                    let value = VALUES[usize::from(value) % VALUES.len()];
                    if self.running(id) && self.proposed.insert((id, value.to_owned())) {
                        self.request(
                            id,
                            &format!("propose {value}"),
                            Some(value),
                            usize::from(cut),
                        );
                    }
                }
                Step::Timeout { node, cut } => {
                    let id = self.pick(node);
                    self.request(id, "timeout", None, usize::from(cut));
                }
                Step::Beat { node, cut } => {
                    let id = self.pick(node);
                    self.request(id, "beat", None, usize::from(cut));
                }
                Step::Deliver { index, cut } => {
                    if let Some(message) = self.take(index) {
                        self.deliver(message, usize::from(cut));
                    }
                }
                Step::Drop { index } => {
                    let _ = self.take(index);
                }
                Step::Duplicate { index } => {
                    let copy = self
                        .net
                        .get(usize::from(index) % self.net.len().max(1))
                        .cloned();
                    if let (true, Some(message)) = (self.net.len() < NET_CAP, copy) {
                        self.net.push(message);
                    }
                }
                Step::Crash { node } => {
                    let id = self.pick(node);
                    self.machines[slot(id)] = None;
                }
                Step::Restart { node, cut } => {
                    let id = self.pick(node);
                    self.restart(id, usize::from(cut));
                }
            }
        }

        fn take(&mut self, index: u8) -> Option<(u8, u8, String)> {
            if self.net.is_empty() {
                return None;
            }
            let at = usize::from(index) % self.net.len();
            Some(self.net.remove(at))
        }

        fn deliver(&mut self, (from, to, payload): (u8, u8, String), cut: usize) {
            if self.running(to) {
                self.request(to, &format!("recv {from} {payload}"), None, cut);
            }
        }

        fn restart(&mut self, id: u8, cut: usize) {
            if self.running(id) {
                return;
            }
            let slot = slot(id);
            self.incarnation[slot].clear();
            self.machines[slot] = Some(Machine::new());
            let line = format!("start {id} {} {}", self.n, self.durable[slot]);
            self.request(id, &line, None, cut);
        }

        fn request(&mut self, id: u8, line: &str, proposed: Option<&str>, cut: usize) {
            let slot = slot(id);
            let output = match self.machines[slot].as_mut() {
                Some(machine) => machine.answer(line),
                None => return,
            };
            let actions = parse_actions(&output, id, self.n);
            let answers = actions
                .iter()
                .filter(|act| matches!(act, Act::Accept | Act::Refuse))
                .count();
            if proposed.is_some() {
                assert_eq!(answers, 1, "R4: propose {line:?} got {output:?}");
            } else {
                assert_eq!(answers, 0, "R4: {line:?} got {output:?}");
            }
            for (index, action) in actions.into_iter().enumerate() {
                if index == cut {
                    self.machines[slot] = None;
                    return;
                }
                self.execute(id, action, proposed);
            }
        }

        fn execute(&mut self, id: u8, action: Act, proposed: Option<&str>) {
            match action {
                Act::Accept => {
                    let value = proposed.expect("accept only answers a propose");
                    *self.accepts.entry(value.to_owned()).or_insert(0) += 1;
                }
                Act::Refuse => {}
                Act::Persist(blob) => self.durable[slot(id)] = blob,
                Act::Send(to, payload) => self.net.push((id, to, payload)),
                Act::Commit(value) => self.commit(id, &value),
            }
        }

        fn commit(&mut self, id: u8, value: &str) {
            let slot = slot(id);
            let position = self.incarnation[slot].len();
            if let Some(existing) = self.canonical.get(position) {
                assert_eq!(existing, value, "R1: node {id} disagrees at {position}");
            } else {
                assert_eq!(position, self.canonical.len(), "R1: gap at node {id}");
                let count = self.committed.get(value).copied().unwrap_or(0);
                let accepted = self.accepts.get(value).copied().unwrap_or(0);
                assert!(
                    count < accepted,
                    "R2: {value} committed {} times, accepted {accepted}",
                    count + 1
                );
                self.canonical.push(value.to_owned());
                *self.committed.entry(value.to_owned()).or_insert(0) += 1;
            }
            self.incarnation[slot].push(value.to_owned());
        }

        fn settle(&mut self, keep_down: u8) {
            let majority = usize::from(self.n) / 2 + 1;
            let allowed_down = usize::from(self.n) - majority;
            let mut down = Vec::new();
            for id in 1..=self.n {
                let wanted = (keep_down >> (id - 1)) & 1 == 1;
                if wanted && down.len() < allowed_down {
                    down.push(id);
                }
            }
            for id in 1..=self.n {
                if down.contains(&id) {
                    self.machines[slot(id)] = None;
                } else {
                    self.restart(id, usize::MAX);
                }
            }
            let mut accepted: Vec<String> = Vec::new();
            for round in 0..ROUNDS {
                let mut budget = 10_000usize;
                while let Some(message) = self.take(0) {
                    budget = budget.checked_sub(1).expect("R3: messages never settle");
                    self.deliver(message, usize::MAX);
                }
                for id in 1..=self.n {
                    self.request(id, "beat", None, usize::MAX);
                }
                let done = accepted.iter().any(|value| {
                    (1..=self.n)
                        .all(|id| !self.running(id) || self.incarnation[slot(id)].contains(value))
                });
                if done {
                    return;
                }
                let value = format!("r{round}");
                for id in 1..=self.n {
                    if self.running(id) && self.proposed.insert((id, value.clone())) {
                        self.request(id, &format!("propose {value}"), Some(&value), usize::MAX);
                    }
                }
                if self.accepts.get(&value).is_some_and(|count| *count > 0) {
                    accepted.push(value);
                } else {
                    let id = self.pick(u8::try_from(round).expect("small round"));
                    self.request(id, "timeout", None, usize::MAX);
                }
            }
            panic!(
                "R3: no accepted value committed everywhere within {ROUNDS} rounds: accepted {accepted:?}"
            );
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(1000))]

        #[test]
        fn r1_and_r2_hold_under_every_schedule(n in cluster_size(), steps in steps()) {
            let mut cluster = Cluster::new(n);
            for step in steps {
                cluster.apply(step);
            }
        }

        #[test]
        fn r3_progress_after_crashes_and_losses_stop(
            n in cluster_size(),
            steps in steps(),
            keep_down in 0u8..32,
        ) {
            let mut cluster = Cluster::new(n);
            for step in steps {
                cluster.apply(step);
            }
            cluster.settle(keep_down);
        }

        #[test]
        fn r4_each_propose_gets_one_answer_and_nothing_else_does(
            lines in prop::collection::vec(request_line(), 0..120),
        ) {
            let mut machine = Machine::new();
            let start = machine.answer("start 1 3 -");
            assert_eq!(start, "-");
            for line in lines {
                let output = machine.answer(&line);
                let actions = parse_actions(&output, 1, 3);
                let answers = actions
                    .iter()
                    .filter(|act| matches!(act, Act::Accept | Act::Refuse))
                    .count();
                let expected = usize::from(line.starts_with("propose "));
                assert_eq!(answers, expected, "R4: {line:?} got {output:?}");
            }
        }
    }

    fn request_line() -> impl Strategy<Value = String> {
        prop_oneof![
            Just("timeout".to_owned()),
            Just("beat".to_owned()),
            (0usize..4).prop_map(|value| format!("propose {}", VALUES[value])),
            (2u8..=3, payload()).prop_map(|(from, payload)| format!("recv {from} {payload}")),
        ]
    }

    fn payload() -> impl Strategy<Value = String> {
        let entry = (0u64..6, 0usize..5).prop_map(|(term, value)| match value {
            0 => format!("{term}.-"),
            v => format!("{term}.{}", VALUES[v % VALUES.len()]),
        });
        prop_oneof![
            (0u64..6, 0usize..6, 0u64..6)
                .prop_map(|(term, last, last_term)| format!("pv:{term}:{last}:{last_term}")),
            (0u64..6, any::<bool>())
                .prop_map(|(term, granted)| format!("pr:{term}:{}", u8::from(granted))),
            (0u64..6, 0usize..6, 0u64..6)
                .prop_map(|(term, last, last_term)| format!("rv:{term}:{last}:{last_term}")),
            (0u64..6, any::<bool>())
                .prop_map(|(term, granted)| format!("rr:{term}:{}", u8::from(granted))),
            (
                0u64..6,
                0usize..6,
                0u64..6,
                0usize..6,
                prop::collection::vec(entry.clone(), 0..4)
            )
                .prop_map(|(term, prev, prev_term, commit, entries)| format!(
                    "ae:{term}:{prev}:{prev_term}:{commit}:{}",
                    entries.join(",")
                )),
            (0u64..6, any::<bool>(), 0usize..6)
                .prop_map(|(term, ok, index)| format!("ar:{term}:{}:{index}", u8::from(ok))),
        ]
    }
}
