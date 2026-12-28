use std::collections::{BTreeMap, VecDeque};

use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};

pub trait Program {
    fn answer(&mut self, line: &str) -> String;
}

impl Program for solution::Machine {
    fn answer(&mut self, line: &str) -> String {
        solution::Machine::answer(self, line)
    }
}

pub type Factory = fn() -> Box<dyn Program>;

fn real() -> Box<dyn Program> {
    Box::new(solution::Machine::new())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    Agreement,
    Honest,
    Progress,
    OneAnswer,
    Format,
}

#[derive(Clone, Debug)]
pub struct Violation {
    pub rule: Rule,
    pub what: String,
}

fn violation(rule: Rule, what: String) -> Violation {
    Violation { rule, what }
}

#[derive(Clone, Copy, Debug)]
pub enum Event {
    Deliver {
        pick: usize,
        keep: bool,
        cut: Option<usize>,
    },
    Drop {
        pick: usize,
    },
    Timeout {
        node: usize,
        cut: Option<usize>,
    },
    Beat {
        node: usize,
        cut: Option<usize>,
    },
    Propose {
        node: usize,
        fresh: bool,
        cut: Option<usize>,
    },
    Crash {
        node: usize,
    },
    Flood {
        losses: u64,
        cut: Option<usize>,
    },
    BeatAll,
    ProposeAll {
        fresh: bool,
        cut: Option<usize>,
    },
    Restart {
        node: usize,
        cut: Option<usize>,
    },
}

#[derive(Clone, Debug)]
pub struct Scenario {
    pub n: usize,
    pub events: Vec<Event>,
    pub settle: Settle,
}

#[derive(Clone, Debug)]
pub struct Settle {
    pub revive: Vec<bool>,
    pub timeouts: Vec<usize>,
    pub order: Vec<usize>,
    pub propose_first: bool,
    pub one_wave: bool,
}

struct Run {
    node: usize,
    commits: Vec<String>,
}

enum Kind {
    Propose(String),
    Other,
}

fn valid_text(text: &str, max: usize) -> bool {
    !text.is_empty()
        && text.len() <= max
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_:,.=/+-".contains(&b))
}

fn valid_value(text: &str) -> bool {
    (1..=6).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric())
}

pub struct World {
    n: usize,
    factory: Factory,
    nodes: Vec<Option<Box<dyn Program>>>,
    blobs: Vec<String>,
    current: Vec<Option<usize>>,
    runs: Vec<Run>,
    net: VecDeque<(usize, usize, String)>,
    accepted: BTreeMap<String, usize>,
    proposed: Vec<(String, Vec<bool>)>,
    fresh: usize,
}

impl World {
    pub fn new(n: usize, factory: Factory) -> Result<Self, Violation> {
        let mut world = Self {
            n,
            factory,
            nodes: (0..=n).map(|_| None).collect(),
            blobs: vec!["-".to_owned(); n + 1],
            current: vec![None; n + 1],
            runs: Vec::new(),
            net: VecDeque::new(),
            accepted: BTreeMap::new(),
            proposed: Vec::new(),
            fresh: 0,
        };
        for node in 1..=n {
            world.start(node, None)?;
        }
        Ok(world)
    }

    fn up(&self, node: usize) -> bool {
        self.nodes[node].is_some()
    }

    fn start(&mut self, node: usize, cut: Option<usize>) -> Result<(), Violation> {
        self.nodes[node] = Some((self.factory)());
        self.runs.push(Run {
            node,
            commits: Vec::new(),
        });
        self.current[node] = Some(self.runs.len() - 1);
        let line = format!("start {node} {} {}", self.n, self.blobs[node]);
        self.request(node, &line, &Kind::Other, cut)
    }

    fn crash(&mut self, node: usize) {
        self.nodes[node] = None;
        self.current[node] = None;
    }

    fn request(
        &mut self,
        node: usize,
        line: &str,
        kind: &Kind,
        cut: Option<usize>,
    ) -> Result<(), Violation> {
        let Some(program) = self.nodes[node].as_mut() else {
            return Ok(());
        };
        let output = program.answer(line);
        let actions: Vec<&str> = if output == "-" {
            Vec::new()
        } else {
            output.split(';').collect()
        };
        let answers = actions
            .iter()
            .filter(|a| **a == "accept" || **a == "refuse")
            .count();
        let expected = usize::from(matches!(kind, Kind::Propose(_)));
        if answers != expected {
            return Err(violation(
                Rule::OneAnswer,
                format!("node {node} answered `{line}` with {answers} accept/refuse: {output}"),
            ));
        }
        let limit = cut.unwrap_or(usize::MAX);
        for (k, action) in actions.iter().enumerate() {
            if k >= limit {
                self.crash(node);
                return Ok(());
            }
            self.act(node, action, kind)?;
        }
        Ok(())
    }

    fn act(&mut self, node: usize, action: &str, kind: &Kind) -> Result<(), Violation> {
        let parts: Vec<&str> = action.split(' ').collect();
        match parts.as_slice() {
            ["send", to, payload] => {
                let to: usize = to.parse().map_err(|_| {
                    violation(Rule::Format, format!("node {node} bad target: {action}"))
                })?;
                if to == 0 || to > self.n || to == node || !valid_text(payload, 100_000) {
                    return Err(violation(
                        Rule::Format,
                        format!("node {node} bad send to {to}, {} chars", payload.len()),
                    ));
                }
                self.net.push_back((node, to, (*payload).to_owned()));
            }
            ["persist", blob] => {
                if !valid_text(blob, 100_000) {
                    return Err(violation(
                        Rule::Format,
                        format!("node {node} bad blob of {} chars", blob.len()),
                    ));
                }
                self.blobs[node] = (*blob).to_owned();
            }
            ["commit", value] => {
                if !valid_value(value) {
                    return Err(violation(Rule::Format, format!("bad commit {action}")));
                }
                self.commit(node, value)?;
            }
            ["accept"] => {
                if let Kind::Propose(value) = kind {
                    *self.accepted.entry(value.clone()).or_default() += 1;
                }
            }
            ["refuse"] => {}
            _ => {
                return Err(violation(
                    Rule::Format,
                    format!("node {node} printed `{action}`"),
                ));
            }
        }
        Ok(())
    }

    fn commit(&mut self, node: usize, value: &str) -> Result<(), Violation> {
        let run = self.current[node].expect("an up node has a run");
        self.runs[run].commits.push(value.to_owned());
        let count = self.runs[run]
            .commits
            .iter()
            .filter(|v| v.as_str() == value)
            .count();
        let accepted = self.accepted.get(value).copied().unwrap_or(0);
        if count > accepted {
            return Err(violation(
                Rule::Honest,
                format!("node {node} committed {value} {count} times, accepted {accepted} times"),
            ));
        }
        let position = self.runs[run].commits.len() - 1;
        for (other, other_run) in self.runs.iter().enumerate() {
            if other != run
                && let Some(theirs) = other_run.commits.get(position)
                && theirs != value
            {
                return Err(violation(
                    Rule::Agreement,
                    format!(
                        "node {node} committed {value} at {position}, node {} committed {theirs}",
                        other_run.node
                    ),
                ));
            }
        }
        Ok(())
    }

    fn deliver(&mut self, at: usize, keep: bool, cut: Option<usize>) -> Result<(), Violation> {
        let Some((from, to, payload)) = (if keep {
            self.net.get(at).cloned()
        } else {
            self.net.remove(at)
        }) else {
            return Ok(());
        };
        self.deliver_message(from, to, &payload, cut)
    }

    fn deliver_message(
        &mut self,
        from: usize,
        to: usize,
        payload: &str,
        cut: Option<usize>,
    ) -> Result<(), Violation> {
        if !self.up(to) {
            return Ok(());
        }
        self.request(to, &format!("recv {from} {payload}"), &Kind::Other, cut)
    }

    fn value_for(&mut self, node: usize, fresh: bool) -> String {
        if !fresh
            && let Some((value, to)) = self.proposed.iter_mut().rev().find(|(_, to)| !to[node])
        {
            to[node] = true;
            return value.clone();
        }
        self.fresh += 1;
        let value = format!("v{}", self.fresh);
        let mut to = vec![false; self.n + 1];
        to[node] = true;
        self.proposed.push((value.clone(), to));
        value
    }

    fn propose(&mut self, node: usize, fresh: bool, cut: Option<usize>) -> Result<bool, Violation> {
        if !self.up(node) {
            return Ok(false);
        }
        let value = self.value_for(node, fresh);
        let before = self.accepted.get(&value).copied().unwrap_or(0);
        let line = format!("propose {value}");
        self.request(node, &line, &Kind::Propose(value.clone()), cut)?;
        Ok(self.accepted.get(&value).copied().unwrap_or(0) > before)
    }

    pub fn step(&mut self, event: Event) -> Result<(), Violation> {
        let node_of = |k: usize| k % self.n + 1;
        match event {
            Event::Deliver { pick, keep, cut } => {
                if !self.net.is_empty() {
                    self.deliver(pick % self.net.len(), keep, cut)?;
                }
            }
            Event::Drop { pick } => {
                if !self.net.is_empty() {
                    self.net.remove(pick % self.net.len());
                }
            }
            Event::Timeout { node, cut } => {
                let node = node_of(node);
                self.request(node, "timeout", &Kind::Other, cut)?;
            }
            Event::Beat { node, cut } => {
                let node = node_of(node);
                self.request(node, "beat", &Kind::Other, cut)?;
            }
            Event::Propose { node, fresh, cut } => {
                self.propose(node_of(node), fresh, cut)?;
            }
            Event::Crash { node } => self.crash(node_of(node)),
            Event::Flood { losses, cut } => {
                let count = self.net.len();
                for k in 0..count {
                    let lost = (losses >> (k % 64)) & 1 == 1;
                    let cut = if k == count / 2 { cut } else { None };
                    if lost {
                        self.net.pop_front();
                    } else {
                        self.deliver(0, false, cut)?;
                    }
                }
            }
            Event::ProposeAll { fresh, cut } => {
                for node in 1..=self.n {
                    self.propose(node, fresh, cut)?;
                }
            }
            Event::BeatAll => {
                for node in 1..=self.n {
                    self.request(node, "beat", &Kind::Other, None)?;
                }
            }
            Event::Restart { node, cut } => {
                let node = node_of(node);
                if !self.up(node) {
                    self.start(node, cut)?;
                }
            }
        }
        Ok(())
    }

    fn deliver_all(&mut self) -> Result<(), Violation> {
        self.deliver_in_order(&[], false)
    }

    fn deliver_in_order(&mut self, order: &[usize], one_wave: bool) -> Result<(), Violation> {
        let pick = |turn: usize, len: usize| {
            if order.is_empty() {
                0
            } else {
                order[turn % order.len()] % len
            }
        };
        if one_wave {
            let mut wave = std::mem::take(&mut self.net);
            let mut turn = 0usize;
            while !wave.is_empty() {
                let (from, to, payload) = wave.remove(pick(turn, wave.len())).unwrap();
                turn += 1;
                self.deliver_message(from, to, &payload, None)?;
            }
            return Ok(());
        }
        for turn in 0..1_000_000usize {
            if self.net.is_empty() {
                return Ok(());
            }
            self.deliver(pick(turn, self.net.len()), false, None)?;
        }
        Err(violation(
            Rule::Progress,
            "messages never settle".to_owned(),
        ))
    }

    fn propose_everywhere(
        &mut self,
        up: &[usize],
        accepted: &mut Vec<String>,
    ) -> Result<bool, Violation> {
        let mut any = false;
        for &node in up {
            let before = self.fresh;
            if self.propose(node, true, None)? {
                any = true;
                accepted.push(format!("v{}", before + 1));
            }
        }
        Ok(any)
    }

    fn committed_everywhere(&self, value: &str) -> bool {
        (1..=self.n).filter(|&node| self.up(node)).all(|node| {
            let run = self.current[node].expect("an up node has a run");
            self.runs[run].commits.iter().any(|v| v == value)
        })
    }

    pub fn settle(&mut self, plan: &Settle) -> Result<(), Violation> {
        let Settle {
            revive,
            timeouts,
            order,
            propose_first,
            one_wave,
        } = plan;
        for node in 1..=self.n {
            if !self.up(node) && revive.get(node - 1).copied().unwrap_or(false) {
                self.start(node, None)?;
            }
        }
        for node in 1..=self.n {
            let up = (1..=self.n).filter(|&k| self.up(k)).count();
            if up > self.n / 2 {
                break;
            }
            if !self.up(node) {
                self.start(node, None)?;
            }
        }
        let up: Vec<usize> = (1..=self.n).filter(|&k| self.up(k)).collect();
        let mut stable_accepted: Vec<String> = Vec::new();
        let mut next_timeout = 0usize;
        for _round in 0..30 {
            let mut any = false;
            if *propose_first {
                any = self.propose_everywhere(&up, &mut stable_accepted)?;
            }
            self.deliver_in_order(order, *one_wave)?;
            if stable_accepted.iter().any(|v| self.committed_everywhere(v)) {
                return Ok(());
            }
            for &node in &up {
                self.request(node, "beat", &Kind::Other, None)?;
            }
            if !*propose_first {
                any = self.propose_everywhere(&up, &mut stable_accepted)?;
            }
            if !any {
                let pick = timeouts.get(next_timeout % timeouts.len().max(1)).copied();
                let node = up[pick.unwrap_or(0) % up.len()];
                next_timeout += 1;
                self.request(node, "timeout", &Kind::Other, None)?;
            }
        }
        self.deliver_in_order(order, *one_wave)?;
        if stable_accepted.iter().any(|v| self.committed_everywhere(v)) {
            return Ok(());
        }
        Err(violation(
            Rule::Progress,
            format!(
                "after 30 stable rounds no new value is committed on all of {up:?}; accepted {stable_accepted:?}"
            ),
        ))
    }
}

pub fn simulate(factory: Factory, scenario: &Scenario) -> Result<(), Violation> {
    let mut world = World::new(scenario.n, factory)?;
    for &event in &scenario.events {
        world.step(event)?;
    }
    world.settle(&scenario.settle)
}

fn cut() -> impl Strategy<Value = Option<usize>> {
    prop_oneof![14 => Just(None), 1 => (0usize..6).prop_map(Some)]
}

fn losses() -> impl Strategy<Value = u64> {
    prop_oneof![
        3 => Just(0u64),
        1 => any::<u64>(),
        3 => (any::<u64>(), any::<u64>(), any::<u64>()).prop_map(|(a, b, c)| a & b & c),
    ]
}

fn event() -> impl Strategy<Value = Event> {
    let node = 0usize..5;
    prop_oneof![
        8 => (any::<usize>(), prop::bool::weighted(0.1), cut())
            .prop_map(|(pick, keep, cut)| Event::Deliver { pick, keep, cut }),
        1 => any::<usize>().prop_map(|pick| Event::Drop { pick }),
        2 => (node.clone(), cut()).prop_map(|(node, cut)| Event::Timeout { node, cut }),
        2 => (node.clone(), cut()).prop_map(|(node, cut)| Event::Beat { node, cut }),
        4 => (node.clone(), any::<bool>(), cut())
            .prop_map(|(node, fresh, cut)| Event::Propose { node, fresh, cut }),
        3 => (any::<bool>(), cut()).prop_map(|(fresh, cut)| Event::ProposeAll { fresh, cut }),
        1 => node.clone().prop_map(|node| Event::Crash { node }),
        6 => (losses(), cut()).prop_map(|(losses, cut)| Event::Flood { losses, cut }),
        3 => Just(Event::BeatAll),
        2 => (node, cut()).prop_map(|(node, cut)| Event::Restart { node, cut }),
    ]
}

pub fn scenario() -> impl Strategy<Value = Scenario> {
    (
        prop_oneof![Just(3usize), Just(5usize)],
        prop::collection::vec(event(), 0..250),
        prop::collection::vec(any::<bool>(), 5),
        prop::collection::vec(0usize..5, 1..6),
        prop_oneof![
            Just(Vec::new()),
            prop::collection::vec(any::<usize>(), 1..20)
        ],
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(
            |(n, events, revive, timeouts, order, propose_first, one_wave)| Scenario {
                n,
                events,
                settle: Settle {
                    revive,
                    timeouts,
                    order,
                    propose_first,
                    one_wave,
                },
            },
        )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(20_000))]

    #[test]
    fn the_real_node_keeps_every_rule(scenario in scenario()) {
        if let Err(v) = simulate(real, &scenario) {
            prop_assert!(false, "{:?}: {}", v.rule, v.what);
        }
    }
}

fn wrap(inner: fn(&str, String) -> String) -> Box<dyn Program> {
    struct Wrapped(solution::Machine, fn(&str, String) -> String);
    impl Program for Wrapped {
        fn answer(&mut self, line: &str) -> String {
            let out = self.0.answer(line);
            (self.1)(line, out)
        }
    }
    Box::new(Wrapped(solution::Machine::new(), inner))
}

fn map_actions(out: &str, f: impl Fn(Vec<String>) -> Vec<String>) -> String {
    let actions: Vec<String> = if out == "-" {
        Vec::new()
    } else {
        out.split(';').map(str::to_owned).collect()
    };
    let actions = f(actions);
    if actions.is_empty() {
        "-".to_owned()
    } else {
        actions.join(";")
    }
}

fn grants_every_vote() -> Box<dyn Program> {
    wrap(|_, out| {
        map_actions(&out, |actions| {
            actions
                .into_iter()
                .map(|a| {
                    let parts: Vec<&str> = a.split(' ').collect();
                    match parts.as_slice() {
                        ["send", to, payload] if payload.starts_with("R:") => {
                            let mut fields: Vec<&str> = payload.split(':').collect();
                            fields[2] = "1";
                            format!("send {to} {}", fields.join(":"))
                        }
                        _ => a.clone(),
                    }
                })
                .collect()
        })
    })
}

fn accepts_last() -> Box<dyn Program> {
    wrap(|_, out| {
        map_actions(&out, |actions| {
            let (answer, rest): (Vec<String>, Vec<String>) = actions
                .into_iter()
                .partition(|a| a == "accept" || a == "refuse");
            rest.into_iter().chain(answer).collect()
        })
    })
}

fn commits_twice() -> Box<dyn Program> {
    wrap(|_, out| {
        map_actions(&out, |actions| {
            actions
                .into_iter()
                .flat_map(|a| {
                    if a.starts_with("commit ") {
                        vec![a.clone(), a]
                    } else {
                        vec![a]
                    }
                })
                .collect()
        })
    })
}

fn ignores_nudges() -> Box<dyn Program> {
    struct Deaf(solution::Machine);
    impl Program for Deaf {
        fn answer(&mut self, line: &str) -> String {
            if line.starts_with("recv ") && line.contains(" N:") {
                "-".to_owned()
            } else {
                self.0.answer(line)
            }
        }
    }
    Box::new(Deaf(solution::Machine::new()))
}

fn never_campaigns() -> Box<dyn Program> {
    wrap(|line, out| {
        if line == "timeout" {
            "-".to_owned()
        } else {
            out
        }
    })
}

fn silent_refusal() -> Box<dyn Program> {
    wrap(|_, out| map_actions(&out, |a| a.into_iter().filter(|a| a != "refuse").collect()))
}

fn accepts_on_beat() -> Box<dyn Program> {
    wrap(|line, out| {
        if line == "beat" {
            map_actions(&out, |mut a| {
                a.push("accept".to_owned());
                a
            })
        } else {
            out
        }
    })
}

fn sends_to_self() -> Box<dyn Program> {
    struct Selfish(solution::Machine, usize);
    impl Program for Selfish {
        fn answer(&mut self, line: &str) -> String {
            if let Some(rest) = line.strip_prefix("start ") {
                self.1 = rest.split(' ').next().unwrap().parse().unwrap();
            }
            let out = self.0.answer(line);
            if line == "beat" {
                map_actions(&out, |mut a| {
                    a.push(format!("send {} N:0", self.1));
                    a
                })
            } else {
                out
            }
        }
    }
    Box::new(Selfish(solution::Machine::new(), 0))
}

fn caught(factory: Factory, rule: Rule) -> String {
    let mut runner = TestRunner::new(Config {
        cases: 20_000,
        failure_persistence: None,
        ..Config::default()
    });
    let result = runner.run(&scenario(), |scenario| match simulate(factory, &scenario) {
        Err(v) if v.rule == rule => Err(TestCaseError::fail(v.what)),
        Ok(()) | Err(_) => Ok(()),
    });
    match result {
        Err(proptest::test_runner::TestError::Fail(why, _)) => why.to_string(),
        other => panic!("the {rule:?} check never caught the planted bug: {other:?}"),
    }
}

#[test]
fn agreement_check_catches_votes_granted_to_anyone() {
    println!("{}", caught(grants_every_vote, Rule::Agreement));
}

#[test]
fn honesty_check_catches_accept_after_persist() {
    println!("{}", caught(accepts_last, Rule::Honest));
}

#[test]
fn honesty_check_catches_double_commit() {
    println!("{}", caught(commits_twice, Rule::Honest));
}

#[test]
fn progress_check_catches_a_node_that_never_campaigns() {
    println!("{}", caught(never_campaigns, Rule::Progress));
}

#[test]
fn progress_check_catches_ignored_nudges() {
    println!("{}", caught(ignores_nudges, Rule::Progress));
}

#[test]
fn one_answer_check_catches_silent_refusal() {
    println!("{}", caught(silent_refusal, Rule::OneAnswer));
}

#[test]
fn one_answer_check_catches_accept_on_beat() {
    println!("{}", caught(accepts_on_beat, Rule::OneAnswer));
}

#[test]
fn format_check_catches_sending_to_self() {
    println!("{}", caught(sends_to_self, Rule::Format));
}

#[test]
fn a_full_log_refuses_instead_of_overflowing() {
    let mut world = World::new(3, real).unwrap();
    world.request(1, "timeout", &Kind::Other, None).unwrap();
    world.deliver_all().unwrap();
    let mut accepted = 0;
    let mut refused_when_full = false;
    for _ in 0..solution::MAX_LOG + 20 {
        let took = world.propose(1, true, None).unwrap();
        world.deliver_all().unwrap();
        if took {
            accepted += 1;
        } else {
            refused_when_full = true;
        }
    }
    assert_eq!(accepted, solution::MAX_LOG);
    assert!(refused_when_full);
    world.crash(2);
    world.start(2, None).unwrap();
    world.request(1, "beat", &Kind::Other, None).unwrap();
    world.deliver_all().unwrap();
    world.request(1, "beat", &Kind::Other, None).unwrap();
    world.deliver_all().unwrap();
    assert_eq!(world.runs.last().unwrap().commits.len(), MAX_LOG_COMMITTED);
}

const MAX_LOG_COMMITTED: usize = solution::MAX_LOG;

#[test]
fn the_longest_possible_log_still_fits() {
    let worst = format!("{}.aaaaaa", u64::MAX);
    let entries = vec![worst.as_str(); solution::MAX_LOG].join(",");
    let blob = format!("{}:5:{entries}", u64::MAX);
    let append = format!("A:{}:{}:{}:{}:{entries}", u64::MAX, 0, 0, solution::MAX_LOG);
    assert!(blob.len() <= 100_000, "{}", blob.len());
    assert!(append.len() <= 100_000, "{}", append.len());
}
#[test]
fn a_stale_node_timing_out_again_and_again_still_lets_a_leader_win() {
    let s = Scenario {
        n: 3,
        events: vec![
            Event::Timeout { node: 3, cut: None },
            Event::Crash { node: 2 },
            Event::Deliver {
                pick: 3_455_971_165_074_219_642,
                keep: false,
                cut: None,
            },
            Event::Deliver {
                pick: 9_531_537_892_840_127_053,
                keep: false,
                cut: None,
            },
            Event::Beat { node: 4, cut: None },
            Event::Beat { node: 4, cut: None },
            Event::Beat { node: 4, cut: None },
            Event::Beat { node: 4, cut: None },
            Event::Timeout { node: 4, cut: None },
            Event::Propose {
                node: 0,
                fresh: false,
                cut: None,
            },
        ],
        settle: Settle {
            revive: vec![false; 5],
            timeouts: vec![1],
            order: vec![],
            propose_first: false,
            one_wave: false,
        },
    };
    assert!(simulate(real, &s).is_ok());
    assert!(simulate(ignores_nudges, &s).is_err());
}
#[derive(Default)]
struct Coverage {
    cases: usize,
    committing: usize,
    long_lists: usize,
    restarted_and_committed: usize,
}

#[test]
fn the_chaos_phase_reaches_commits_and_restarts() {
    let mut runner = TestRunner::new(Config {
        cases: 3000,
        failure_persistence: None,
        ..Config::default()
    });
    let coverage = std::cell::RefCell::new(Coverage::default());
    runner
        .run(&scenario(), |scenario| {
            let mut world = World::new(scenario.n, real).unwrap();
            for &event in &scenario.events {
                world.step(event).unwrap();
            }
            let longest = world
                .runs
                .iter()
                .map(|r| r.commits.len())
                .max()
                .unwrap_or(0);
            let committing = world.runs.iter().filter(|r| !r.commits.is_empty()).count();
            let mut c = coverage.borrow_mut();
            c.cases += 1;
            c.committing += usize::from(longest > 0);
            c.long_lists += usize::from(longest > 3);
            c.restarted_and_committed += usize::from(committing > scenario.n);
            Ok(())
        })
        .unwrap();
    let c = coverage.borrow();
    assert!(
        c.committing * 4 > c.cases,
        "{} of {}",
        c.committing,
        c.cases
    );
    assert!(
        c.long_lists * 10 > c.cases,
        "{} of {}",
        c.long_lists,
        c.cases
    );
    assert!(
        c.restarted_and_committed * 50 > c.cases,
        "{} of {}",
        c.restarted_and_committed,
        c.cases
    );
}

fn forgets_everything_on_crash() -> Box<dyn Program> {
    wrap(|_, out| {
        map_actions(&out, |a| {
            a.into_iter()
                .filter(|a| !a.starts_with("persist "))
                .collect()
        })
    })
}

#[test]
fn agreement_check_catches_a_node_that_never_persists() {
    println!("{}", caught(forgets_everything_on_crash, Rule::Agreement));
}
