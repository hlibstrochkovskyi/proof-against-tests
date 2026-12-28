use proptest::prelude::*;
use solution::Machine;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Svc {
    Hotel,
    Flight,
    Card,
}

impl Svc {
    fn idx(self) -> usize {
        match self {
            Self::Hotel => 0,
            Self::Flight => 1,
            Self::Card => 2,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Hotel => "hotel",
            Self::Flight => "flight",
            Self::Card => "card",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s {
            "hotel" => Some(Self::Hotel),
            "flight" => Some(Self::Flight),
            "card" => Some(Self::Card),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Take,
    Undo,
}

impl Op {
    fn as_str(self) -> &'static str {
        match self {
            Self::Take => "take",
            Self::Undo => "undo",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s {
            "take" => Some(Self::Take),
            "undo" => Some(Self::Undo),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SvcState {
    New,
    Held,
    Refused,
    Undone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Booked,
    Failed,
}

#[derive(Clone, Copy, Debug)]
struct NetReq {
    svc: Svc,
    op: Op,
}

#[derive(Clone, Copy, Debug)]
struct NetReply {
    svc: Svc,
    op: Op,
    result: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AbortSeen {
    None,
    Crashed,
    AfterCardTake,
    BeforeCardTake,
}

#[derive(Clone, Debug)]
struct World {
    machine: Machine,
    started: bool,
    persisted: String,
    services: [SvcState; 3],
    refuse: [bool; 3],
    in_flight_req: Vec<NetReq>,
    in_flight_reply: Vec<NetReply>,
    finish: Option<Outcome>,
    ever_sent_card_take: bool,
    abort_seen: AbortSeen,
}

impl World {
    fn new(refuse: [bool; 3]) -> Self {
        Self {
            machine: Machine::new(),
            started: false,
            persisted: "-".to_owned(),
            services: [SvcState::New; 3],
            refuse,
            in_flight_req: Vec::new(),
            in_flight_reply: Vec::new(),
            finish: None,
            ever_sent_card_take: false,
            abort_seen: AbortSeen::None,
        }
    }

    fn check_post_action(&self) -> Result<(), String> {
        match self.finish {
            Some(Outcome::Booked) if self.services != [SvcState::Held; 3] => {
                return Err(format!("R1 violated: services={:?}", self.services));
            }
            Some(Outcome::Failed) if self.services.contains(&SvcState::Held) => {
                return Err(format!("R2 violated: services={:?}", self.services));
            }
            Some(Outcome::Booked | Outcome::Failed) | None => {}
        }
        Ok(())
    }

    fn handle(
        &mut self,
        line: &str,
        crash_after: Option<usize>,
        is_abort: bool,
    ) -> Result<(), String> {
        let resp = self.machine.answer(line);
        let actions: Vec<&str> = if resp == "-" {
            Vec::new()
        } else {
            resp.split(';').collect()
        };

        let limit = crash_after.map_or(actions.len(), |n| n.min(actions.len()));
        for action in actions.iter().take(limit) {
            self.apply_action(action)?;
            self.check_post_action()?;
        }

        let crashed = crash_after.is_some_and(|n| n < actions.len());
        if crashed {
            if is_abort && self.abort_seen == AbortSeen::None {
                self.abort_seen = AbortSeen::Crashed;
            }
            self.machine = Machine::new();
            self.started = false;
        } else if is_abort {
            if !self.ever_sent_card_take {
                self.abort_seen = AbortSeen::BeforeCardTake;
            } else if matches!(self.abort_seen, AbortSeen::None | AbortSeen::Crashed) {
                self.abort_seen = AbortSeen::AfterCardTake;
            }
        }

        Ok(())
    }

    fn apply_action(&mut self, action: &str) -> Result<(), String> {
        let parts: Vec<&str> = action.split(' ').collect();
        match parts.as_slice() {
            ["send", svc_s, op_s] => {
                let svc = Svc::parse(svc_s).ok_or_else(|| format!("bad svc: {svc_s}"))?;
                let op = Op::parse(op_s).ok_or_else(|| format!("bad op: {op_s}"))?;
                if svc == Svc::Card && op == Op::Take {
                    if self.services[0] != SvcState::Held || self.services[1] != SvcState::Held {
                        return Err(format!("R3 violated: services={:?}", self.services));
                    }
                    self.ever_sent_card_take = true;
                }
                self.in_flight_req.push(NetReq { svc, op });
                Ok(())
            }
            ["persist", blob] => {
                if blob.is_empty() || blob.len() > 1000 {
                    return Err(format!("invalid persist len: {}", blob.len()));
                }
                self.persisted = (*blob).to_owned();
                Ok(())
            }
            ["finish", outcome_s] => {
                let outcome = match *outcome_s {
                    "booked" => Outcome::Booked,
                    "failed" => Outcome::Failed,
                    _ => return Err(format!("bad outcome: {outcome_s}")),
                };
                if let Some(prev) = self.finish {
                    if prev != outcome {
                        return Err(format!("R6 violated: prev={prev:?}, now={outcome:?}"));
                    }
                } else {
                    self.finish = Some(outcome);
                }
                if outcome == Outcome::Booked && self.abort_seen == AbortSeen::BeforeCardTake {
                    return Err("R4 violated: booked after abort before card take".to_owned());
                }
                if outcome == Outcome::Failed
                    && self.abort_seen == AbortSeen::None
                    && !self.refuse.contains(&true)
                {
                    return Err("R5 violated: failed without abort or refusal".to_owned());
                }
                Ok(())
            }
            _ => Err(format!("unknown action: {action}")),
        }
    }

    fn deliver_req(&mut self, idx: usize, dup: bool) {
        if self.in_flight_req.is_empty() {
            return;
        }
        let i = idx % self.in_flight_req.len();
        let req = if dup {
            self.in_flight_req[i]
        } else {
            self.in_flight_req.remove(i)
        };
        let state = &mut self.services[req.svc.idx()];
        let result = match (*state, req.op) {
            (SvcState::New, Op::Take) => {
                if self.refuse[req.svc.idx()] {
                    *state = SvcState::Refused;
                    "refused"
                } else {
                    *state = SvcState::Held;
                    "held"
                }
            }
            (SvcState::Held, Op::Take) => "held",
            (SvcState::Refused, Op::Take | Op::Undo) => "refused",
            (SvcState::Undone, Op::Take | Op::Undo) => "undone",
            (SvcState::New, Op::Undo) => "unknown",
            (SvcState::Held, Op::Undo) => {
                *state = SvcState::Undone;
                "undone"
            }
        };
        self.in_flight_reply.push(NetReply {
            svc: req.svc,
            op: req.op,
            result,
        });
    }

    fn drop_req(&mut self, idx: usize) {
        if self.in_flight_req.is_empty() {
            return;
        }
        let i = idx % self.in_flight_req.len();
        self.in_flight_req.remove(i);
    }

    fn drop_reply(&mut self, idx: usize) {
        if self.in_flight_reply.is_empty() {
            return;
        }
        let i = idx % self.in_flight_reply.len();
        self.in_flight_reply.remove(i);
    }

    fn deliver_all_remaining_reqs(&mut self) -> Result<(), String> {
        while !self.in_flight_req.is_empty() {
            self.deliver_req(0, false);
            self.check_post_action()?;
        }
        Ok(())
    }

    fn run_to_finish(&mut self) -> Result<(), String> {
        for _ in 0..40 {
            if self.started {
                self.handle("timer", None, false)?;
            } else {
                let cmd = format!("start {}", self.persisted);
                self.started = true;
                self.handle(&cmd, None, false)?;
            }
            while !self.in_flight_req.is_empty() {
                self.deliver_req(0, false);
                self.check_post_action()?;
            }
            while !self.in_flight_reply.is_empty() {
                let rep = self.in_flight_reply.remove(0);
                let cmd = format!(
                    "recv {} {} {}",
                    rep.svc.as_str(),
                    rep.op.as_str(),
                    rep.result
                );
                self.handle(&cmd, None, false)?;
            }
            if self.finish.is_some() {
                self.deliver_all_remaining_reqs()?;
                return Ok(());
            }
        }
        Err("R7 violated: did not finish within 40 timers".to_owned())
    }
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Timer(Option<usize>),
    Abort(Option<usize>),
    DeliverReq(usize, bool),
    DeliverReply(usize, bool, Option<usize>),
    DropReq(usize),
    DropReply(usize),
}

fn step_strategy() -> impl Strategy<Value = Step> {
    let crash = prop_oneof![
        6 => Just(None),
        1 => Just(Some(0)),
        1 => Just(Some(1)),
        1 => Just(Some(2)),
    ];
    prop_oneof![
        3 => crash.clone().prop_map(Step::Timer),
        1 => crash.clone().prop_map(Step::Abort),
        4 => (0usize..8, any::<bool>()).prop_map(|(i, dup)| Step::DeliverReq(i, dup)),
        4 => (0usize..8, any::<bool>(), crash).prop_map(|(i, dup, c)| Step::DeliverReply(i, dup, c)),
        1 => (0usize..8).prop_map(Step::DropReq),
        1 => (0usize..8).prop_map(Step::DropReply),
    ]
}

fn run_scenario(refuse: [bool; 3], steps: &[Step]) -> Result<(), String> {
    let mut world = World::new(refuse);
    let start_cmd = format!("start {}", world.persisted);
    world.started = true;
    world.handle(&start_cmd, None, false)?;

    for &step in steps {
        if !world.started {
            let cmd = format!("start {}", world.persisted);
            world.started = true;
            world.handle(&cmd, None, false)?;
        }
        match step {
            Step::Timer(crash) => {
                world.handle("timer", crash, false)?;
            }
            Step::Abort(crash) => {
                world.handle("abort", crash, true)?;
            }
            Step::DeliverReq(i, dup) => {
                world.deliver_req(i, dup);
                world.check_post_action()?;
            }
            Step::DeliverReply(i, dup, crash) => {
                if !world.in_flight_reply.is_empty() {
                    let idx = i % world.in_flight_reply.len();
                    let rep = if dup {
                        world.in_flight_reply[idx]
                    } else {
                        world.in_flight_reply.remove(idx)
                    };
                    let cmd = format!(
                        "recv {} {} {}",
                        rep.svc.as_str(),
                        rep.op.as_str(),
                        rep.result
                    );
                    world.handle(&cmd, crash, false)?;
                }
            }
            Step::DropReq(i) => {
                world.drop_req(i);
            }
            Step::DropReply(i) => {
                world.drop_reply(i);
            }
        }
    }

    world.run_to_finish()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn random_schedules_satisfy_all_rules(
        refuse in prop::array::uniform3(any::<bool>()),
        steps in prop::collection::vec(step_strategy(), 0..60),
    ) {
        prop_assert_eq!(run_scenario(refuse, &steps), Ok(()));
    }
}

#[test]
fn planted_bug_r3_is_caught() {
    let mut world = World::new([false, false, false]);
    let res = world.apply_action("send card take");
    assert!(res.is_err());
}

#[test]
fn planted_bug_r6_is_caught() {
    let mut world = World::new([false, false, false]);
    world.finish = Some(Outcome::Booked);
    let res = world.apply_action("finish failed");
    assert!(res.is_err());
}
