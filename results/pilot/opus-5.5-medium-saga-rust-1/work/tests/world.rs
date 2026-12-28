use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config, TestCaseError, TestRunner};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Rule {
    Format,
    R1,
    R2,
    R3,
    R4,
    R5,
    R6,
    R7,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Svc {
    Hotel,
    Flight,
    Card,
}

const SERVICES: [Svc; 3] = [Svc::Hotel, Svc::Flight, Svc::Card];

impl Svc {
    fn name(self) -> &'static str {
        match self {
            Svc::Hotel => "hotel",
            Svc::Flight => "flight",
            Svc::Card => "card",
        }
    }

    fn parse(token: &str) -> Option<Svc> {
        SERVICES.into_iter().find(|s| s.name() == token)
    }

    fn index(self) -> usize {
        match self {
            Svc::Hotel => 0,
            Svc::Flight => 1,
            Svc::Card => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Take,
    Undo,
}

impl Op {
    fn name(self) -> &'static str {
        match self {
            Op::Take => "take",
            Op::Undo => "undo",
        }
    }

    fn parse(token: &str) -> Option<Op> {
        match token {
            "take" => Some(Op::Take),
            "undo" => Some(Op::Undo),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SState {
    New,
    Held,
    Refused,
    Undone,
}

impl SState {
    fn name(self) -> &'static str {
        match self {
            SState::New => "unknown",
            SState::Held => "held",
            SState::Refused => "refused",
            SState::Undone => "undone",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Booked,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Action {
    Send(Svc, Op),
    Persist(String),
    Finish(Outcome),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Msg {
    ToService(Svc, Op),
    ToCoord(Svc, Op, SState),
}

fn valid_blob(blob: &str) -> bool {
    (1..=1000).contains(&blob.len())
        && blob
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_:,.=/+-".contains(c))
}

fn parse_action(text: &str) -> Option<Action> {
    let tokens: Vec<&str> = text.split(' ').collect();
    match tokens.as_slice() {
        ["send", s, o] => Some(Action::Send(Svc::parse(s)?, Op::parse(o)?)),
        ["persist", blob] if valid_blob(blob) => Some(Action::Persist((*blob).to_owned())),
        ["finish", "booked"] => Some(Action::Finish(Outcome::Booked)),
        ["finish", "failed"] => Some(Action::Finish(Outcome::Failed)),
        _ => None,
    }
}

fn parse_answer(line: &str) -> Option<Vec<Action>> {
    if line == "-" {
        return Some(Vec::new());
    }
    line.split(';').map(parse_action).collect()
}

trait Coordinator {
    fn answer(&mut self, line: &str) -> String;
}

impl Coordinator for solution::Machine {
    fn answer(&mut self, line: &str) -> String {
        solution::Machine::answer(self, line)
    }
}

type Factory = fn() -> Box<dyn Coordinator>;

fn real() -> Box<dyn Coordinator> {
    Box::new(solution::Machine::new())
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Deliver(usize, Option<usize>),
    Duplicate(usize),
    Lose(usize),
    Timer(Option<usize>),
    Abort(Option<usize>),
    Crash(Option<usize>),
}

#[derive(Clone, Debug)]
struct Scenario {
    holds: [bool; 3],
    steps: Vec<Step>,
    calm_seed: u64,
}

#[derive(Default)]
struct CardHistory {
    take_sent: bool,
    any_refused: bool,
}

#[derive(Default)]
struct CustomerHistory {
    abort_before_card: bool,
    any_abort: bool,
}

struct World {
    factory: Factory,
    coord: Box<dyn Coordinator>,
    persisted: Option<String>,
    services: [SState; 3],
    holds: [bool; 3],
    net: Vec<Msg>,
    finishes: Vec<Outcome>,
    card: CardHistory,
    customer: CustomerHistory,
    violations: BTreeSet<Rule>,
}

impl World {
    fn new(factory: Factory, holds: [bool; 3]) -> World {
        let mut world = World {
            factory,
            coord: factory(),
            persisted: None,
            services: [SState::New; 3],
            holds,
            net: Vec::new(),
            finishes: Vec::new(),
            card: CardHistory::default(),
            customer: CustomerHistory::default(),
            violations: BTreeSet::new(),
        };
        world.restart(None);
        world
    }

    fn start_line(&self) -> String {
        format!("start {}", self.persisted.as_deref().unwrap_or("-"))
    }

    fn restart(&mut self, crash_in_start: Option<usize>) {
        self.coord = (self.factory)();
        let line = self.start_line();
        if self.request(&line, crash_in_start) {
            self.restart(None);
        }
    }

    fn request(&mut self, line: &str, crash: Option<usize>) -> bool {
        let out = self.coord.answer(line);
        let Some(actions) = parse_answer(&out) else {
            self.violations.insert(Rule::Format);
            return false;
        };
        let limit = crash.map_or(actions.len(), |k| k.min(actions.len()));
        for action in &actions[..limit] {
            self.execute(action);
        }
        let handled = crash.is_none_or(|k| k >= actions.len());
        if line == "abort" && handled && !self.card.take_sent {
            self.customer.abort_before_card = true;
        }
        self.check_states();
        crash.is_some()
    }

    fn request_and_recover(&mut self, line: &str, crash: Option<usize>) {
        if self.request(line, crash) {
            self.restart(None);
        }
    }

    fn execute(&mut self, action: &Action) {
        match action {
            Action::Send(service, op) => {
                if *service == Svc::Card && *op == Op::Take {
                    if self.services[0] != SState::Held || self.services[1] != SState::Held {
                        self.violations.insert(Rule::R3);
                    }
                    self.card.take_sent = true;
                }
                self.net.push(Msg::ToService(*service, *op));
            }
            Action::Persist(blob) => self.persisted = Some(blob.clone()),
            Action::Finish(outcome) => {
                if self.finishes.iter().any(|f| f != outcome) {
                    self.violations.insert(Rule::R6);
                }
                if self.customer.abort_before_card && *outcome == Outcome::Booked {
                    self.violations.insert(Rule::R4);
                }
                self.finishes.push(*outcome);
            }
        }
    }

    fn check_states(&mut self) {
        if self.finishes.contains(&Outcome::Booked)
            && self.services.iter().any(|s| *s != SState::Held)
        {
            self.violations.insert(Rule::R1);
        }
        if self.finishes.contains(&Outcome::Failed) && self.services.contains(&SState::Held) {
            self.violations.insert(Rule::R2);
        }
    }

    fn deliver_service(&mut self, service: Svc, op: Op) {
        let i = service.index();
        let state = self.services[i];
        let next = match (op, state) {
            (Op::Take, SState::New) => {
                if self.holds[i] {
                    SState::Held
                } else {
                    self.card.any_refused = true;
                    SState::Refused
                }
            }
            (Op::Undo, SState::Held) => SState::Undone,
            (Op::Take | Op::Undo, other) => other,
        };
        self.services[i] = next;
        self.net.push(Msg::ToCoord(service, op, next));
        self.check_states();
    }

    fn deliver(&mut self, index: usize, crash: Option<usize>) {
        if self.net.is_empty() {
            return;
        }
        let msg = self.net.remove(index % self.net.len());
        match msg {
            Msg::ToService(service, op) => self.deliver_service(service, op),
            Msg::ToCoord(service, op, reply) => {
                let line = format!("recv {} {} {}", service.name(), op.name(), reply.name());
                self.request_and_recover(&line, crash);
            }
        }
    }

    fn step(&mut self, step: Step) {
        match step {
            Step::Deliver(index, crash) => self.deliver(index, crash),
            Step::Duplicate(index) => {
                if !self.net.is_empty() {
                    let msg = self.net[index % self.net.len()];
                    self.net.push(msg);
                }
            }
            Step::Lose(index) => {
                if !self.net.is_empty() {
                    let len = self.net.len();
                    self.net.remove(index % len);
                }
            }
            Step::Timer(crash) => self.request_and_recover("timer", crash),
            Step::Abort(crash) => {
                self.customer.any_abort = true;
                self.request_and_recover("abort", crash);
            }
            Step::Crash(crash_in_start) => self.restart(crash_in_start),
        }
    }

    fn drain(&mut self, seed: &mut u64) {
        let mut budget = 100_000;
        while !self.net.is_empty() && budget > 0 {
            budget -= 1;
            *seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let index = usize::try_from(*seed >> 33).unwrap();
            self.deliver(index, None);
        }
        if !self.net.is_empty() {
            self.violations.insert(Rule::R7);
        }
    }

    fn calm(&mut self, mut seed: u64) {
        let mut timers = 0;
        loop {
            self.drain(&mut seed);
            if !self.finishes.is_empty() {
                break;
            }
            if timers == 40 {
                self.violations.insert(Rule::R7);
                return;
            }
            timers += 1;
            self.request_and_recover("timer", None);
        }
        for _ in 0..3 {
            self.request_and_recover("timer", None);
            self.drain(&mut seed);
        }
        self.restart(None);
        self.drain(&mut seed);
        self.request_and_recover("timer", None);
        self.drain(&mut seed);
    }

    fn check_end(&mut self) {
        if !self.customer.any_abort
            && !self.card.any_refused
            && self.finishes.contains(&Outcome::Failed)
        {
            self.violations.insert(Rule::R5);
        }
        if self.customer.abort_before_card && self.finishes.contains(&Outcome::Booked) {
            self.violations.insert(Rule::R4);
        }
    }
}

fn run(factory: Factory, scenario: &Scenario) -> BTreeSet<Rule> {
    let mut world = World::new(factory, scenario.holds);
    for &step in &scenario.steps {
        world.step(step);
        world.check_end();
    }
    world.calm(scenario.calm_seed);
    world.check_end();
    world.violations
}

fn crash() -> impl Strategy<Value = Option<usize>> {
    prop_oneof![9 => Just(None), 1 => (0usize..5).prop_map(Some)]
}

fn step(may_abort: bool) -> impl Strategy<Value = Step> {
    let abort_weight = u32::from(may_abort);
    prop_oneof![
        12 => (any::<usize>(), crash()).prop_map(|(i, c)| Step::Deliver(i, c)),
        2 => any::<usize>().prop_map(Step::Duplicate),
        2 => any::<usize>().prop_map(Step::Lose),
        4 => crash().prop_map(Step::Timer),
        abort_weight => crash().prop_map(Step::Abort),
        1 => prop::option::of(0usize..5).prop_map(Step::Crash),
    ]
}

fn hold() -> impl Strategy<Value = bool> {
    prop::bool::weighted(0.85)
}

fn scenario() -> impl Strategy<Value = Scenario> {
    (
        [hold(), hold(), hold()],
        any::<bool>(),
        any::<u64>(),
        0usize..80,
    )
        .prop_flat_map(|(holds, may_abort, calm_seed, len)| {
            prop::collection::vec(step(may_abort), len).prop_map(move |steps| Scenario {
                holds,
                steps,
                calm_seed,
            })
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(20_000))]

    #[test]
    fn every_rule_holds_under_any_schedule(scenario in scenario()) {
        let violations = run(real, &scenario);
        prop_assert!(violations.is_empty(), "{:?}", violations);
    }
}

#[test]
fn the_world_reaches_every_outcome() {
    let mut runner = TestRunner::new(Config::with_cases(2000));
    let mut booked = 0;
    let mut failed = 0;
    let mut paid_back = 0;
    for _ in 0..2000 {
        let scenario = scenario().new_tree(&mut runner).unwrap().current();
        let mut world = World::new(real, scenario.holds);
        for &s in &scenario.steps {
            world.step(s);
        }
        world.calm(scenario.calm_seed);
        match world.finishes.first() {
            Some(Outcome::Booked) => booked += 1,
            Some(Outcome::Failed) => failed += 1,
            None => {}
        }
        if world.card.take_sent && world.finishes.first() == Some(&Outcome::Failed) {
            paid_back += 1;
        }
    }
    assert!(booked > 100, "{booked}");
    assert!(failed > 100, "{failed}");
    assert!(paid_back > 10, "{paid_back}");
}

struct Mutant {
    inner: solution::Machine,
    kind: Rule,
    booked: bool,
}

impl Coordinator for Mutant {
    fn answer(&mut self, line: &str) -> String {
        let fed = match (self.kind, line) {
            (Rule::R4, "abort") => return "-".to_owned(),
            (Rule::R5, "recv card take held") => "recv card take refused",
            (Rule::R6, "timer") if self.booked => return "finish failed".to_owned(),
            _ => line,
        };
        let out = self.inner.answer(fed);
        if out.contains("finish booked") {
            self.booked = true;
        }
        let join = |extra: &str| {
            if out == "-" {
                extra.to_owned()
            } else {
                format!("{out};{extra}")
            }
        };
        match self.kind {
            Rule::R1 if out.contains("finish booked") => join("send hotel undo"),
            Rule::R2 if line == "abort" => join("finish failed"),
            Rule::R3 if line == "start -" => join("send card take"),
            Rule::R7 => {
                let kept: Vec<&str> = out.split(';').filter(|a| *a != "send hotel take").collect();
                if kept.is_empty() {
                    "-".to_owned()
                } else {
                    kept.join(";")
                }
            }
            Rule::Format if line == "timer" => join("send hotel"),
            Rule::Format | Rule::R1 | Rule::R2 | Rule::R3 | Rule::R4 | Rule::R5 | Rule::R6 => out,
        }
    }
}

macro_rules! mutant {
    ($name:ident, $rule:expr) => {
        fn $name() -> Box<dyn Coordinator> {
            Box::new(Mutant {
                inner: solution::Machine::new(),
                kind: $rule,
                booked: false,
            })
        }
    };
}

mutant!(mutant_format, Rule::Format);
mutant!(mutant_r1, Rule::R1);
mutant!(mutant_r2, Rule::R2);
mutant!(mutant_r3, Rule::R3);
mutant!(mutant_r4, Rule::R4);
mutant!(mutant_r5, Rule::R5);
mutant!(mutant_r6, Rule::R6);
mutant!(mutant_r7, Rule::R7);

fn caught(factory: Factory, rule: Rule) {
    let mut runner = TestRunner::new(Config {
        cases: 5000,
        failure_persistence: None,
        ..Config::default()
    });
    let result = runner.run(&scenario(), |scenario| {
        if run(factory, &scenario).contains(&rule) {
            Err(TestCaseError::fail("caught"))
        } else {
            Ok(())
        }
    });
    assert!(
        result.is_err(),
        "the check for {rule:?} missed a planted bug"
    );
}

#[test]
fn format_check_catches_planted_bug() {
    caught(mutant_format, Rule::Format);
}

#[test]
fn r1_check_catches_planted_bug() {
    caught(mutant_r1, Rule::R1);
}

#[test]
fn r2_check_catches_planted_bug() {
    caught(mutant_r2, Rule::R2);
}

#[test]
fn r3_check_catches_planted_bug() {
    caught(mutant_r3, Rule::R3);
}

#[test]
fn r4_check_catches_planted_bug() {
    caught(mutant_r4, Rule::R4);
}

#[test]
fn r5_check_catches_planted_bug() {
    caught(mutant_r5, Rule::R5);
}

#[test]
fn r6_check_catches_planted_bug() {
    caught(mutant_r6, Rule::R6);
}

#[test]
fn r7_check_catches_planted_bug() {
    caught(mutant_r7, Rule::R7);
}
