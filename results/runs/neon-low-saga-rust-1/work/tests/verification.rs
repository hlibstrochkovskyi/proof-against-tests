use std::collections::{HashSet, VecDeque};

use proptest::prelude::*;
use solution::{Machine, Op, Outcome, Reply, Service};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum SvcState {
    New,
    Held,
    Refused,
    Undone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Rule {
    R1,
    R2,
    R3,
    R4,
    R5,
    R6,
    R7,
}

trait Coordinator: Clone {
    fn fresh(&self) -> Self;
    fn answer(&mut self, line: &str) -> String;
}

impl Coordinator for Machine {
    fn fresh(&self) -> Self {
        Self::new()
    }

    fn answer(&mut self, line: &str) -> String {
        Machine::answer(self, line)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    BookEarlyR1,
    FailWithHeldR2,
    PayEarlyR3,
    IgnoreAbortR4,
    FailWithoutReasonR5,
    FlipFinishR6,
    NeverFinishR7,
}

#[derive(Clone, Debug)]
struct BuggyMachine {
    inner: Machine,
    fault: Fault,
    saw_finish: bool,
}

impl BuggyMachine {
    fn new(fault: Fault) -> Self {
        Self {
            inner: Machine::new(),
            fault,
            saw_finish: false,
        }
    }
}

impl Coordinator for BuggyMachine {
    fn fresh(&self) -> Self {
        Self::new(self.fault)
    }

    fn answer(&mut self, line: &str) -> String {
        match self.fault {
            Fault::BookEarlyR1 => {
                if line.starts_with("start ") {
                    "persist b;finish booked".to_owned()
                } else {
                    "-".to_owned()
                }
            }
            Fault::FailWithHeldR2 => {
                if line == "recv hotel take held" {
                    "persist f;finish failed".to_owned()
                } else {
                    self.inner.answer(line)
                }
            }
            Fault::PayEarlyR3 => {
                if line == "start -" {
                    "persist p;send card take".to_owned()
                } else {
                    self.inner.answer(line)
                }
            }
            Fault::IgnoreAbortR4 => {
                if line == "abort" {
                    "-".to_owned()
                } else {
                    self.inner.answer(line)
                }
            }
            Fault::FailWithoutReasonR5 => {
                if line == "start -" {
                    "persist f;finish failed".to_owned()
                } else {
                    self.inner.answer(line)
                }
            }
            Fault::FlipFinishR6 => {
                let out = self.inner.answer(line);
                if out.contains("finish booked") {
                    self.saw_finish = true;
                    return out;
                }
                if self.saw_finish && line == "timer" {
                    return "finish failed".to_owned();
                }
                out
            }
            Fault::NeverFinishR7 => "-".to_owned(),
        }
    }
}

const ALL_SERVICES: [Service; 3] = [Service::Hotel, Service::Flight, Service::Card];
const ALL_OPS: [Op; 2] = [Op::Take, Op::Undo];
const ALL_REPLIES: [Reply; 4] = [Reply::Held, Reply::Refused, Reply::Undone, Reply::Unknown];

fn svc_bit(service: Service, op: Op) -> u8 {
    let s = match service {
        Service::Hotel => 0_u8,
        Service::Flight => 1_u8,
        Service::Card => 2_u8,
    };
    let o = match op {
        Op::Take => 0_u8,
        Op::Undo => 1_u8,
    };
    1_u8 << (s * 2 + o)
}

fn reply_bit(service: Service, op: Op, reply: Reply) -> u32 {
    let s = match service {
        Service::Hotel => 0_u32,
        Service::Flight => 1_u32,
        Service::Card => 2_u32,
    };
    let o = match op {
        Op::Take => 0_u32,
        Op::Undo => 1_u32,
    };
    let r = match reply {
        Reply::Held => 0_u32,
        Reply::Refused => 1_u32,
        Reply::Undone => 2_u32,
        Reply::Unknown => 3_u32,
    };
    1_u32 << ((s * 2 + o) * 4 + r)
}

fn svc_str(service: Service) -> &'static str {
    match service {
        Service::Hotel => "hotel",
        Service::Flight => "flight",
        Service::Card => "card",
    }
}

fn op_str(op: Op) -> &'static str {
    match op {
        Op::Take => "take",
        Op::Undo => "undo",
    }
}

fn reply_str(reply: Reply) -> &'static str {
    match reply {
        Reply::Held => "held",
        Reply::Refused => "refused",
        Reply::Undone => "undone",
        Reply::Unknown => "unknown",
    }
}

fn parse_service(s: &str) -> Option<Service> {
    match s {
        "hotel" => Some(Service::Hotel),
        "flight" => Some(Service::Flight),
        "card" => Some(Service::Card),
        _ => None,
    }
}

fn parse_op(s: &str) -> Option<Op> {
    match s {
        "take" => Some(Op::Take),
        "undo" => Some(Op::Undo),
        _ => None,
    }
}

fn valid_blob(blob: &str) -> bool {
    let len = blob.len();
    if len == 0 || len > 1000 {
        return false;
    }
    blob.bytes().all(|b| {
        b.is_ascii_alphanumeric()
            || matches!(b, b'_' | b':' | b',' | b'.' | b'=' | b'/' | b'+' | b'-')
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ProcStatus {
    Crashed,
    Running,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Flag {
    No,
    Yes,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct World<C: Coordinator> {
    coord: C,
    status: ProcStatus,
    durable: String,
    hotel: SvcState,
    flight: SvcState,
    card: SvcState,
    to_service: u8,
    to_coord: u32,
    card_take_sent: Flag,
    abort_handled_before_card_take: Flag,
    any_service_refused: Flag,
    any_abort: Flag,
    first_finish: Option<Outcome>,
    violated: u8,
}

fn rule_bit(rule: Rule) -> u8 {
    match rule {
        Rule::R1 => 1_u8 << 0,
        Rule::R2 => 1_u8 << 1,
        Rule::R3 => 1_u8 << 2,
        Rule::R4 => 1_u8 << 3,
        Rule::R5 => 1_u8 << 4,
        Rule::R6 => 1_u8 << 5,
        Rule::R7 => 1_u8 << 6,
    }
}

impl<C: Coordinator> World<C> {
    fn new(coord: C) -> Self {
        Self {
            coord,
            status: ProcStatus::Crashed,
            durable: "-".to_owned(),
            hotel: SvcState::New,
            flight: SvcState::New,
            card: SvcState::New,
            to_service: 0,
            to_coord: 0,
            card_take_sent: Flag::No,
            abort_handled_before_card_take: Flag::No,
            any_service_refused: Flag::No,
            any_abort: Flag::No,
            first_finish: None,
            violated: 0,
        }
    }

    fn has_violation(&self, rule: Rule) -> bool {
        (self.violated & rule_bit(rule)) != 0
    }

    fn mark_violation(&mut self, rule: Rule) {
        self.violated |= rule_bit(rule);
    }

    fn check_post_invariants(&mut self) {
        if let Some(outcome) = self.first_finish {
            match outcome {
                Outcome::Booked => {
                    if self.hotel != SvcState::Held
                        || self.flight != SvcState::Held
                        || self.card != SvcState::Held
                    {
                        self.mark_violation(Rule::R1);
                    }
                    if self.abort_handled_before_card_take == Flag::Yes {
                        self.mark_violation(Rule::R4);
                    }
                }
                Outcome::Failed => {
                    if self.hotel == SvcState::Held
                        || self.flight == SvcState::Held
                        || self.card == SvcState::Held
                    {
                        self.mark_violation(Rule::R2);
                    }
                    if self.any_service_refused == Flag::No && self.any_abort == Flag::No {
                        self.mark_violation(Rule::R5);
                    }
                }
            }
        }
    }

    fn run_request(&mut self, line: &str, crash_after: Option<usize>, is_abort: bool) {
        let answer = self.coord.answer(line);
        let actions: Vec<&str> = if answer == "-" {
            Vec::new()
        } else {
            answer.split(';').collect()
        };
        let limit = match crash_after {
            Some(k) if k < actions.len() => k,
            Some(_) | None => actions.len(),
        };
        let crashed = crash_after.is_some_and(|k| k <= actions.len());
        for action in actions.iter().take(limit) {
            self.apply_action(action);
        }
        if is_abort {
            self.any_abort = Flag::Yes;
        }
        if crashed {
            self.status = ProcStatus::Crashed;
            self.coord = self.coord.fresh();
        } else if is_abort && self.card_take_sent == Flag::No {
            self.abort_handled_before_card_take = Flag::Yes;
        }
        self.check_post_invariants();
    }

    fn apply_action(&mut self, action: &str) {
        let mut parts = action.split(' ');
        let Some(kind) = parts.next() else {
            return;
        };
        match kind {
            "send" => {
                let (Some(svc_s), Some(op_s)) = (parts.next(), parts.next()) else {
                    return;
                };
                if let (Some(svc), Some(op)) = (parse_service(svc_s), parse_op(op_s)) {
                    if svc == Service::Card && op == Op::Take {
                        if self.hotel != SvcState::Held || self.flight != SvcState::Held {
                            self.mark_violation(Rule::R3);
                        }
                        self.card_take_sent = Flag::Yes;
                    }
                    self.to_service |= svc_bit(svc, op);
                }
            }
            "persist" => {
                if let Some(blob) = parts.next()
                    && valid_blob(blob)
                {
                    self.durable = blob.to_owned();
                }
            }
            "finish" => {
                let outcome = match parts.next() {
                    Some("booked") => Outcome::Booked,
                    Some("failed") => Outcome::Failed,
                    _ => return,
                };
                match self.first_finish {
                    None => self.first_finish = Some(outcome),
                    Some(prev) if prev != outcome => self.mark_violation(Rule::R6),
                    Some(_) => {}
                }
            }
            _ => {}
        }
    }

    fn step_start(&mut self, crash_after: Option<usize>) {
        if self.status == ProcStatus::Running {
            return;
        }
        self.status = ProcStatus::Running;
        let line = format!("start {}", self.durable);
        self.run_request(&line, crash_after, false);
    }

    fn step_timer(&mut self, crash_after: Option<usize>) {
        if self.status == ProcStatus::Crashed {
            return;
        }
        self.run_request("timer", crash_after, false);
    }

    fn step_abort(&mut self, crash_after: Option<usize>) {
        if self.status == ProcStatus::Crashed {
            return;
        }
        self.run_request("abort", crash_after, true);
    }

    fn step_deliver_to_service(&mut self, service: Service, op: Op, refuse_if_new: bool) {
        if (self.to_service & svc_bit(service, op)) == 0 {
            return;
        }
        let state = match service {
            Service::Hotel => &mut self.hotel,
            Service::Flight => &mut self.flight,
            Service::Card => &mut self.card,
        };
        let reply = match (*state, op) {
            (SvcState::New, Op::Take) => {
                if refuse_if_new {
                    *state = SvcState::Refused;
                    self.any_service_refused = Flag::Yes;
                    Reply::Refused
                } else {
                    *state = SvcState::Held;
                    Reply::Held
                }
            }
            (SvcState::New, Op::Undo) => Reply::Unknown,
            (SvcState::Held, Op::Take) => Reply::Held,
            (SvcState::Held, Op::Undo) => {
                *state = SvcState::Undone;
                Reply::Undone
            }
            (SvcState::Refused, Op::Take | Op::Undo) => Reply::Refused,
            (SvcState::Undone, Op::Take | Op::Undo) => Reply::Undone,
        };
        self.to_coord |= reply_bit(service, op, reply);
        self.check_post_invariants();
    }

    fn step_deliver_to_coord(
        &mut self,
        service: Service,
        op: Op,
        reply: Reply,
        crash_after: Option<usize>,
    ) {
        if self.status == ProcStatus::Crashed {
            return;
        }
        if (self.to_coord & reply_bit(service, op, reply)) == 0 {
            return;
        }
        let line = format!(
            "recv {} {} {}",
            svc_str(service),
            op_str(op),
            reply_str(reply)
        );
        self.run_request(&line, crash_after, false);
    }

    fn drain_until_finish(&mut self, refuse_mask: u8) -> Option<u32> {
        if self.status == ProcStatus::Crashed {
            self.step_start(None);
        }
        for timer in 0..=40_u32 {
            for _ in 0..6_u8 {
                for service in ALL_SERVICES {
                    let refuse = match service {
                        Service::Hotel => (refuse_mask & 1) != 0,
                        Service::Flight => (refuse_mask & 2) != 0,
                        Service::Card => (refuse_mask & 4) != 0,
                    };
                    for op in ALL_OPS {
                        self.step_deliver_to_service(service, op, refuse);
                    }
                }
                for service in ALL_SERVICES {
                    for op in ALL_OPS {
                        for reply in ALL_REPLIES {
                            self.step_deliver_to_coord(service, op, reply, None);
                        }
                    }
                }
            }
            if self.first_finish.is_some() {
                return Some(timer);
            }
            if timer < 40 {
                self.step_timer(None);
            }
        }
        self.mark_violation(Rule::R7);
        None
    }
}

#[derive(Clone, Copy, Debug)]
enum Event {
    Start(Option<usize>),
    Timer(Option<usize>),
    Abort(Option<usize>),
    DeliverToService(Service, Op, bool),
    DeliverToCoord(Service, Op, Reply, Option<usize>),
}

fn arb_service() -> impl Strategy<Value = Service> {
    prop_oneof![
        Just(Service::Hotel),
        Just(Service::Flight),
        Just(Service::Card),
    ]
}

fn arb_op() -> impl Strategy<Value = Op> {
    prop_oneof![Just(Op::Take), Just(Op::Undo)]
}

fn arb_reply() -> impl Strategy<Value = Reply> {
    prop_oneof![
        Just(Reply::Held),
        Just(Reply::Refused),
        Just(Reply::Undone),
        Just(Reply::Unknown),
    ]
}

fn arb_crash() -> impl Strategy<Value = Option<usize>> {
    prop_oneof![
        5 => Just(None),
        1 => (0_usize..=4_usize).prop_map(Some),
    ]
}

fn arb_event() -> impl Strategy<Value = Event> {
    prop_oneof![
        2 => arb_crash().prop_map(Event::Start),
        3 => arb_crash().prop_map(Event::Timer),
        2 => arb_crash().prop_map(Event::Abort),
        5 => (arb_service(), arb_op(), any::<bool>())
            .prop_map(|(s, o, r)| Event::DeliverToService(s, o, r)),
        5 => (arb_service(), arb_op(), arb_reply(), arb_crash())
            .prop_map(|(s, o, r, c)| Event::DeliverToCoord(s, o, r, c)),
    ]
}

fn run_trace<C: Coordinator>(coord: C, events: &[Event], refuse_mask: u8) -> World<C> {
    let mut world = World::new(coord);
    world.step_start(None);
    for &event in events {
        match event {
            Event::Start(c) => world.step_start(c),
            Event::Timer(c) => world.step_timer(c),
            Event::Abort(c) => world.step_abort(c),
            Event::DeliverToService(s, o, r) => world.step_deliver_to_service(s, o, r),
            Event::DeliverToCoord(s, o, r, c) => world.step_deliver_to_coord(s, o, r, c),
        }
    }
    world.drain_until_finish(refuse_mask);
    world
}

fn action_count(coord: &Machine, line: &str) -> usize {
    let mut copy = coord.clone();
    let ans = copy.answer(line);
    if ans == "-" {
        0
    } else {
        ans.split(';').count()
    }
}

#[test]
fn exhaustive_model_check_proves_all_rules() {
    let initial = World::new(Machine::new());
    let mut visited: HashSet<World<Machine>> = HashSet::new();
    let mut queue: VecDeque<World<Machine>> = VecDeque::new();
    visited.insert(initial.clone());
    queue.push_back(initial);

    let mut max_timers = 0_u32;

    while let Some(state) = queue.pop_front() {
        assert_eq!(state.violated, 0, "rule violated in state: {state:?}");

        for refuse_mask in [0_u8, 7_u8] {
            let mut drained = state.clone();
            let timers = drained.drain_until_finish(refuse_mask);
            assert!(timers.is_some(), "R7 failed from state: {state:?}");
            assert_eq!(
                drained.violated, 0,
                "violation during drain from state: {state:?}"
            );
            if let Some(t) = timers
                && t > max_timers
            {
                max_timers = t;
            }
        }

        let mut next_states: Vec<World<Machine>> = Vec::new();

        if state.status == ProcStatus::Running {
            let n_timer = action_count(&state.coord, "timer");
            for crash in (0..=n_timer).map(Some).chain(std::iter::once(None)) {
                let mut next = state.clone();
                next.step_timer(crash);
                next_states.push(next);
            }

            let n_abort = action_count(&state.coord, "abort");
            for crash in (0..=n_abort).map(Some).chain(std::iter::once(None)) {
                let mut next = state.clone();
                next.step_abort(crash);
                next_states.push(next);
            }

            for service in ALL_SERVICES {
                for op in ALL_OPS {
                    for reply in ALL_REPLIES {
                        if (state.to_coord & reply_bit(service, op, reply)) != 0 {
                            let line = format!(
                                "recv {} {} {}",
                                svc_str(service),
                                op_str(op),
                                reply_str(reply)
                            );
                            let n = action_count(&state.coord, &line);
                            for crash in (0..=n).map(Some).chain(std::iter::once(None)) {
                                let mut next = state.clone();
                                next.step_deliver_to_coord(service, op, reply, crash);
                                next_states.push(next);
                            }
                        }
                    }
                }
            }
        } else {
            let line = format!("start {}", state.durable);
            let n = action_count(&state.coord, &line);
            for crash in (0..=n).map(Some).chain(std::iter::once(None)) {
                let mut next = state.clone();
                next.step_start(crash);
                next_states.push(next);
            }
        }

        for service in ALL_SERVICES {
            for op in ALL_OPS {
                if (state.to_service & svc_bit(service, op)) != 0 {
                    for refuse in [false, true] {
                        let mut next = state.clone();
                        next.step_deliver_to_service(service, op, refuse);
                        next_states.push(next);
                    }
                }
            }
        }

        for next in next_states {
            if visited.insert(next.clone()) {
                queue.push_back(next);
            }
        }
    }

    assert!(visited.len() > 100);
    assert!(max_timers <= 40);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn random_r1_booked_means_booked(
        events in prop::collection::vec(arb_event(), 0..60),
        refuse_mask in 0_u8..8_u8,
    ) {
        let world = run_trace(Machine::new(), &events, refuse_mask);
        prop_assert!(!world.has_violation(Rule::R1));
    }

    #[test]
    fn random_r2_failed_means_nothing(
        events in prop::collection::vec(arb_event(), 0..60),
        refuse_mask in 0_u8..8_u8,
    ) {
        let world = run_trace(Machine::new(), &events, refuse_mask);
        prop_assert!(!world.has_violation(Rule::R2));
    }

    #[test]
    fn random_r3_pay_last(
        events in prop::collection::vec(arb_event(), 0..60),
        refuse_mask in 0_u8..8_u8,
    ) {
        let world = run_trace(Machine::new(), &events, refuse_mask);
        prop_assert!(!world.has_violation(Rule::R3));
    }

    #[test]
    fn random_r4_listen_to_customer(
        events in prop::collection::vec(arb_event(), 0..60),
        refuse_mask in 0_u8..8_u8,
    ) {
        let world = run_trace(Machine::new(), &events, refuse_mask);
        prop_assert!(!world.has_violation(Rule::R4));
    }

    #[test]
    fn random_r5_no_excuses(
        events in prop::collection::vec(arb_event(), 0..60),
        refuse_mask in 0_u8..8_u8,
    ) {
        let world = run_trace(Machine::new(), &events, refuse_mask);
        prop_assert!(!world.has_violation(Rule::R5));
    }

    #[test]
    fn random_r6_one_result(
        events in prop::collection::vec(arb_event(), 0..60),
        refuse_mask in 0_u8..8_u8,
    ) {
        let world = run_trace(Machine::new(), &events, refuse_mask);
        prop_assert!(!world.has_violation(Rule::R6));
    }

    #[test]
    fn random_r7_finishes(
        events in prop::collection::vec(arb_event(), 0..60),
        refuse_mask in 0_u8..8_u8,
    ) {
        let world = run_trace(Machine::new(), &events, refuse_mask);
        prop_assert!(!world.has_violation(Rule::R7));
    }
}

#[test]
fn planted_bug_r1_is_caught() {
    let world = run_trace(BuggyMachine::new(Fault::BookEarlyR1), &[], 0);
    assert!(world.has_violation(Rule::R1));
}

#[test]
fn planted_bug_r2_is_caught() {
    let events = [
        Event::DeliverToService(Service::Hotel, Op::Take, false),
        Event::DeliverToCoord(Service::Hotel, Op::Take, Reply::Held, None),
    ];
    let world = run_trace(BuggyMachine::new(Fault::FailWithHeldR2), &events, 0);
    assert!(world.has_violation(Rule::R2));
}

#[test]
fn planted_bug_r3_is_caught() {
    let world = run_trace(BuggyMachine::new(Fault::PayEarlyR3), &[], 0);
    assert!(world.has_violation(Rule::R3));
}

#[test]
fn planted_bug_r4_is_caught() {
    let events = [Event::Abort(None)];
    let world = run_trace(BuggyMachine::new(Fault::IgnoreAbortR4), &events, 0);
    assert!(world.has_violation(Rule::R4));
}

#[test]
fn planted_bug_r5_is_caught() {
    let world = run_trace(BuggyMachine::new(Fault::FailWithoutReasonR5), &[], 0);
    assert!(world.has_violation(Rule::R5));
}

#[test]
fn planted_bug_r6_is_caught() {
    let mut world = run_trace(BuggyMachine::new(Fault::FlipFinishR6), &[], 0);
    world.step_timer(None);
    assert!(world.has_violation(Rule::R6));
}

#[test]
fn planted_bug_r7_is_caught() {
    let world = run_trace(BuggyMachine::new(Fault::NeverFinishR7), &[], 0);
    assert!(world.has_violation(Rule::R7));
}
