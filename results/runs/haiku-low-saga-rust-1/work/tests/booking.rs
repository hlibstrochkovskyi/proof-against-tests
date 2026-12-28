use proptest::collection::vec;
use proptest::prelude::*;
use solution::Machine;
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Who {
    Hotel,
    Flight,
    Card,
}

const WHO: [Who; 3] = [Who::Hotel, Who::Flight, Who::Card];

impl Who {
    fn parse(word: &str) -> Option<Self> {
        match word {
            "hotel" => Some(Self::Hotel),
            "flight" => Some(Self::Flight),
            "card" => Some(Self::Card),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Hotel => "hotel",
            Self::Flight => "flight",
            Self::Card => "card",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Take,
    Undo,
}

impl Op {
    fn parse(word: &str) -> Option<Self> {
        match word {
            "take" => Some(Self::Take),
            "undo" => Some(Self::Undo),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Take => "take",
            Self::Undo => "undo",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    New,
    Held,
    Refused,
    Undone,
}

#[derive(Clone, Copy, Debug)]
struct Service {
    state: State,
    accepts: bool,
}

impl Service {
    fn answer(&mut self, op: Op) -> &'static str {
        match (self.state, op) {
            (State::New, Op::Take) => {
                if self.accepts {
                    self.state = State::Held;
                    "held"
                } else {
                    self.state = State::Refused;
                    "refused"
                }
            }
            (State::Held, Op::Take) => "held",
            (State::Refused, Op::Take | Op::Undo) => "refused",
            (State::Undone, Op::Take | Op::Undo) => "undone",
            (State::New, Op::Undo) => "unknown",
            (State::Held, Op::Undo) => {
                self.state = State::Undone;
                "undone"
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fate {
    Deliver,
    Lose,
    Duplicate,
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Timer,
    Abort,
    Exec,
    Crash,
    Restart,
    ToService(usize, Fate),
    ToMachine(usize, Fate),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Start,
    Timer,
    Abort,
    Reply,
}

const MAX_DRAIN: usize = 10_000;
const MAX_TIMERS: usize = 40;

#[allow(clippy::struct_excessive_bools)]
struct World {
    services: [Service; 3],
    to_services: Vec<(Who, Op)>,
    to_machine: Vec<(Who, Op, &'static str)>,
    machine: Option<Machine>,
    durable: String,
    pending: VecDeque<String>,
    kind: Kind,
    finished: Option<String>,
    aborted: bool,
    must_fail: bool,
    card_sent: bool,
    refused: bool,
}

impl World {
    fn new(accepts: [bool; 3]) -> Self {
        let service = |accepts| Service {
            state: State::New,
            accepts,
        };
        Self {
            services: [
                service(accepts[0]),
                service(accepts[1]),
                service(accepts[2]),
            ],
            to_services: Vec::new(),
            to_machine: Vec::new(),
            machine: Some(Machine::new()),
            durable: "-".to_owned(),
            pending: VecDeque::new(),
            kind: Kind::Start,
            finished: None,
            aborted: false,
            must_fail: false,
            card_sent: false,
            refused: false,
        }
    }

    fn index(who: Who) -> usize {
        match who {
            Who::Hotel => 0,
            Who::Flight => 1,
            Who::Card => 2,
        }
    }

    fn state(&self, who: Who) -> State {
        self.services[Self::index(who)].state
    }

    fn all_held(&self) -> bool {
        WHO.iter().all(|&who| self.state(who) == State::Held)
    }

    fn ask(&mut self, kind: Kind, line: &str) -> Result<(), String> {
        let Some(machine) = self.machine.as_mut() else {
            return Err("asked a process that is not running".to_owned());
        };
        let answer = machine.answer(line);
        self.kind = kind;
        self.pending = if answer == "-" {
            VecDeque::new()
        } else {
            answer.split(';').map(str::to_owned).collect()
        };
        if self.pending.is_empty() {
            self.complete();
        }
        Ok(())
    }

    fn complete(&mut self) {
        if self.kind == Kind::Abort && !self.card_sent {
            self.must_fail = true;
        }
    }

    fn exec(&mut self) -> Result<(), String> {
        let Some(action) = self.pending.pop_front() else {
            return Ok(());
        };
        if let Some(blob) = action.strip_prefix("persist ") {
            let legal = !blob.is_empty()
                && blob.len() <= 1000
                && blob
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_:,.=/+-".contains(c));
            if !legal {
                return Err(format!("illegal persist {blob}"));
            }
            self.durable = blob.to_owned();
        } else if let Some(rest) = action.strip_prefix("send ") {
            let words: Vec<&str> = rest.split(' ').collect();
            let [who, op] = words.as_slice() else {
                return Err(format!("bad send {action}"));
            };
            let (Some(who), Some(op)) = (Who::parse(who), Op::parse(op)) else {
                return Err(format!("bad send {action}"));
            };
            if who == Who::Card && op == Op::Take {
                if self.state(Who::Hotel) != State::Held || self.state(Who::Flight) != State::Held {
                    return Err("R3: card take sent before hotel and flight were held".to_owned());
                }
                self.card_sent = true;
            }
            self.to_services.push((who, op));
        } else if let Some(outcome) = action.strip_prefix("finish ") {
            self.finish(outcome)?;
        } else {
            return Err(format!("unknown action {action}"));
        }
        if self.pending.is_empty() {
            self.complete();
        }
        Ok(())
    }

    fn finish(&mut self, outcome: &str) -> Result<(), String> {
        self.refresh();
        match outcome {
            "booked" => {
                if self.must_fail {
                    return Err("R4: booked after an abort came before any card take".to_owned());
                }
                if !self.all_held() {
                    return Err("R1: booked while a service is not held".to_owned());
                }
            }
            "failed" => {
                if !self.aborted && !self.refused {
                    return Err("R5: failed although nobody refused or aborted".to_owned());
                }
            }
            _ => return Err(format!("unknown outcome {outcome}")),
        }
        if let Some(previous) = &self.finished
            && previous != outcome
        {
            return Err(format!("R6: finished {previous} and then {outcome}"));
        }
        self.finished = Some(outcome.to_owned());
        Ok(())
    }

    fn refresh(&mut self) {
        if WHO.iter().any(|&who| self.state(who) == State::Refused) {
            self.refused = true;
        }
    }

    fn check(&mut self) -> Result<(), String> {
        self.refresh();
        match self.finished.as_deref() {
            Some("booked") if !self.all_held() => {
                Err("R1: booked but a service left held".to_owned())
            }
            Some("failed") if WHO.iter().any(|&who| self.state(who) == State::Held) => {
                Err("R2: failed but a service is held".to_owned())
            }
            Some(_) | None => Ok(()),
        }
    }

    fn deliver_to_service(&mut self, index: usize, fate: Fate) {
        let Some(&(who, op)) = self.to_services.get(index) else {
            return;
        };
        if fate != Fate::Duplicate {
            self.to_services.remove(index);
        }
        if fate == Fate::Lose {
            return;
        }
        let reply = self.services[Self::index(who)].answer(op);
        self.to_machine.push((who, op, reply));
    }

    fn deliver_to_machine(&mut self, index: usize, fate: Fate) -> Result<(), String> {
        let Some(&(who, op, reply)) = self.to_machine.get(index) else {
            return Ok(());
        };
        if fate != Fate::Duplicate {
            self.to_machine.remove(index);
        }
        if fate == Fate::Lose {
            return Ok(());
        }
        let line = format!("recv {} {} {}", who.name(), op.name(), reply);
        self.ask(Kind::Reply, &line)
    }

    fn step(&mut self, step: Step) -> Result<(), String> {
        let alive = self.machine.is_some();
        let idle = self.pending.is_empty();
        match (step, alive, idle) {
            (Step::Exec, _, _) => self.exec(),
            (Step::Crash, true, _) => {
                self.machine = None;
                self.pending.clear();
                Ok(())
            }
            (Step::Restart, false, true) => {
                self.machine = Some(Machine::new());
                let line = format!("start {}", self.durable);
                self.ask(Kind::Start, &line)
            }
            (Step::Timer, true, true) => self.ask(Kind::Timer, "timer"),
            (Step::Abort, true, true) => {
                self.aborted = true;
                self.ask(Kind::Abort, "abort")
            }
            (Step::ToService(index, fate), true, true) => {
                self.deliver_to_service(index, fate);
                Ok(())
            }
            (Step::ToMachine(index, fate), true, true) => self.deliver_to_machine(index, fate),
            _ => Ok(()),
        }
    }

    fn drain(&mut self) -> Result<(), String> {
        for _ in 0..MAX_DRAIN {
            if !self.pending.is_empty() {
                self.exec()?;
            } else if !self.to_services.is_empty() {
                self.deliver_to_service(0, Fate::Deliver);
            } else if !self.to_machine.is_empty() {
                self.deliver_to_machine(0, Fate::Deliver)?;
            } else {
                return Ok(());
            }
            self.check()?;
        }
        Err("the messages never settle".to_owned())
    }

    fn quiet(&mut self) -> Result<(), String> {
        if self.machine.is_none() {
            self.step(Step::Restart)?;
        }
        self.drain()?;
        for _ in 0..MAX_TIMERS {
            if self.finished.is_some() {
                return Ok(());
            }
            self.ask(Kind::Timer, "timer")?;
            self.drain()?;
        }
        if self.finished.is_some() {
            Ok(())
        } else {
            Err(format!("R7: not finished within {MAX_TIMERS} timers"))
        }
    }

    fn run(&mut self, steps: &[Step]) -> Result<(), String> {
        for &step in steps {
            self.step(step)?;
            self.check()?;
        }
        self.quiet()
    }
}

fn fate() -> impl Strategy<Value = Fate> {
    prop_oneof![
        4 => Just(Fate::Deliver),
        1 => Just(Fate::Lose),
        1 => Just(Fate::Duplicate),
    ]
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        2 => Just(Step::Timer),
        1 => Just(Step::Abort),
        4 => Just(Step::Exec),
        1 => Just(Step::Crash),
        2 => Just(Step::Restart),
        3 => (0..8usize, fate()).prop_map(|(index, fate)| Step::ToService(index, fate)),
        3 => (0..8usize, fate()).prop_map(|(index, fate)| Step::ToMachine(index, fate)),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn every_rule_holds_under_crashes_losses_and_aborts(
        accepts in (any::<bool>(), any::<bool>(), any::<bool>()),
        steps in vec(step(), 0..300),
    ) {
        let mut world = World::new([accepts.0, accepts.1, accepts.2]);
        prop_assert_eq!(world.run(&steps), Ok(()));
    }

    #[test]
    fn every_rule_holds_when_nobody_aborts_and_everything_accepts(
        steps in vec(step(), 0..300),
    ) {
        let mut world = World::new([true, true, true]);
        let steps: Vec<Step> = steps
            .into_iter()
            .filter(|step| !matches!(step, Step::Abort))
            .collect();
        prop_assert_eq!(world.run(&steps), Ok(()));
        prop_assert_eq!(world.finished.as_deref(), Some("booked"));
    }
}
