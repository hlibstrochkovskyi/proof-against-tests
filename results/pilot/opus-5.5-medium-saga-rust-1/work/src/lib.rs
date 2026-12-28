use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Service {
    Hotel,
    Flight,
    Card,
}

impl Service {
    fn parse(token: &str) -> Option<Self> {
        match token {
            "hotel" => Some(Self::Hotel),
            "flight" => Some(Self::Flight),
            "card" => Some(Self::Card),
            _ => None,
        }
    }

    fn leg(self) -> Option<Leg> {
        match self {
            Self::Hotel => Some(Leg::Hotel),
            Self::Flight => Some(Leg::Flight),
            Self::Card => None,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Op {
    Take,
    Undo,
}

impl Op {
    fn parse(token: &str) -> Option<Self> {
        match token {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Reply {
    Held,
    Refused,
    Undone,
    Unknown,
}

impl Reply {
    fn parse(token: &str) -> Option<Self> {
        match token {
            "held" => Some(Self::Held),
            "refused" => Some(Self::Refused),
            "undone" => Some(Self::Undone),
            "unknown" => Some(Self::Unknown),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Outcome {
    Booked,
    Failed,
}

impl Outcome {
    fn name(self) -> &'static str {
        match self {
            Self::Booked => "booked",
            Self::Failed => "failed",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Leg {
    Hotel,
    Flight,
}

impl Leg {
    const BOTH: [Self; 2] = [Self::Hotel, Self::Flight];

    fn service(self) -> Service {
        match self {
            Self::Hotel => Service::Hotel,
            Self::Flight => Service::Flight,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct Pair<T> {
    hotel: T,
    flight: T,
}

impl<T: Copy> Pair<T> {
    fn get(self, leg: Leg) -> T {
        match leg {
            Leg::Hotel => self.hotel,
            Leg::Flight => self.flight,
        }
    }

    fn set(&mut self, leg: Leg, value: T) {
        match leg {
            Leg::Hotel => self.hotel = value,
            Leg::Flight => self.flight = value,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Stage {
    Reserving,
    Paying,
    Cancelling,
    Done(Outcome),
}

impl Stage {
    fn parse(blob: &str) -> Option<Self> {
        match blob {
            "reserving" => Some(Self::Reserving),
            "paying" => Some(Self::Paying),
            "cancelling" => Some(Self::Cancelling),
            "booked" => Some(Self::Done(Outcome::Booked)),
            "failed" => Some(Self::Done(Outcome::Failed)),
            _ => None,
        }
    }

    fn blob(self) -> &'static str {
        match self {
            Self::Reserving => "reserving",
            Self::Paying => "paying",
            Self::Cancelling => "cancelling",
            Self::Done(Outcome::Booked) => "booked",
            Self::Done(Outcome::Failed) => "failed",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Request {
    Start(Option<Stage>),
    Timer,
    Recv(Service, Op, Reply),
    Abort,
}

impl Request {
    fn parse(line: &str) -> Option<Self> {
        let tokens: Vec<&str> = line.split(' ').collect();
        match tokens.as_slice() {
            ["start", "-"] => Some(Self::Start(None)),
            ["start", blob] => Some(Self::Start(Some(
                Stage::parse(blob).unwrap_or(Stage::Cancelling),
            ))),
            ["timer"] => Some(Self::Timer),
            ["abort"] => Some(Self::Abort),
            ["recv", service, op, reply] => Some(Self::Recv(
                Service::parse(service)?,
                Op::parse(op)?,
                Reply::parse(reply)?,
            )),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Action {
    Send(Service, Op),
    Persist(Stage),
    Finish(Outcome),
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Send(service, op) => write!(f, "send {} {}", service.name(), op.name()),
            Self::Persist(stage) => write!(f, "persist {}", stage.blob()),
            Self::Finish(outcome) => write!(f, "finish {}", outcome.name()),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum State {
    #[default]
    NotStarted,
    Reserving {
        held: Pair<bool>,
    },
    Paying,
    Cancelling {
        settled: Pair<bool>,
    },
    Done(Outcome),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Machine {
    state: State,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        let actions = match Request::parse(line) {
            Some(request) => self.handle(request),
            None => Vec::new(),
        };
        if actions.is_empty() {
            return "-".to_owned();
        }
        actions
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(";")
    }

    fn handle(&mut self, request: Request) -> Vec<Action> {
        if let Request::Start(stage) = request {
            return self.start(stage);
        }
        match self.state {
            State::NotStarted | State::Done(_) => Vec::new(),
            State::Reserving { held } => self.reserving(held, request),
            State::Paying => self.paying(request),
            State::Cancelling { settled } => self.cancelling(settled, request),
        }
    }

    fn start(&mut self, stage: Option<Stage>) -> Vec<Action> {
        match stage {
            None => {
                self.state = State::Reserving {
                    held: Pair::default(),
                };
                let mut actions = vec![Action::Persist(Stage::Reserving)];
                actions.extend(Leg::BOTH.map(|leg| Action::Send(leg.service(), Op::Take)));
                actions
            }
            Some(Stage::Reserving) => {
                self.state = State::Reserving {
                    held: Pair::default(),
                };
                Leg::BOTH
                    .map(|leg| Action::Send(leg.service(), Op::Take))
                    .to_vec()
            }
            Some(Stage::Paying) => {
                self.state = State::Paying;
                vec![Action::Send(Service::Card, Op::Take)]
            }
            Some(Stage::Cancelling) => {
                self.state = State::Cancelling {
                    settled: Pair::default(),
                };
                Leg::BOTH
                    .map(|leg| Action::Send(leg.service(), Op::Undo))
                    .to_vec()
            }
            Some(Stage::Done(outcome)) => {
                self.state = State::Done(outcome);
                vec![Action::Finish(outcome)]
            }
        }
    }

    fn reserving(&mut self, mut held: Pair<bool>, request: Request) -> Vec<Action> {
        match request {
            Request::Timer => Leg::BOTH
                .into_iter()
                .filter(|&leg| !held.get(leg))
                .map(|leg| Action::Send(leg.service(), Op::Take))
                .collect(),
            Request::Abort => self.begin_cancel(Pair::default()),
            Request::Recv(service, Op::Take, reply) => {
                let Some(leg) = service.leg() else {
                    return Vec::new();
                };
                match reply {
                    Reply::Held => {
                        held.set(leg, true);
                        if held.hotel && held.flight {
                            self.state = State::Paying;
                            vec![
                                Action::Persist(Stage::Paying),
                                Action::Send(Service::Card, Op::Take),
                            ]
                        } else {
                            self.state = State::Reserving { held };
                            Vec::new()
                        }
                    }
                    Reply::Refused => {
                        let mut settled = Pair::default();
                        settled.set(leg, true);
                        self.begin_cancel(settled)
                    }
                    Reply::Undone | Reply::Unknown => Vec::new(),
                }
            }
            Request::Start(_) | Request::Recv(_, Op::Undo, _) => Vec::new(),
        }
    }

    fn paying(&mut self, request: Request) -> Vec<Action> {
        match request {
            Request::Timer => vec![Action::Send(Service::Card, Op::Take)],
            Request::Recv(Service::Card, Op::Take, Reply::Held) => self.finish(Outcome::Booked),
            Request::Recv(Service::Card, Op::Take, Reply::Refused) => {
                self.begin_cancel(Pair::default())
            }
            Request::Start(_) | Request::Abort | Request::Recv(..) => Vec::new(),
        }
    }

    fn begin_cancel(&mut self, settled: Pair<bool>) -> Vec<Action> {
        self.state = State::Cancelling { settled };
        let mut actions = vec![Action::Persist(Stage::Cancelling)];
        actions.extend(self.after_settle(settled));
        actions
    }

    fn cancelling(&mut self, mut settled: Pair<bool>, request: Request) -> Vec<Action> {
        match request {
            Request::Timer => Leg::BOTH
                .into_iter()
                .filter(|&leg| !settled.get(leg))
                .map(|leg| Action::Send(leg.service(), Op::Undo))
                .collect(),
            Request::Recv(service, op, reply) => {
                let Some(leg) = service.leg() else {
                    return Vec::new();
                };
                if settled.get(leg) {
                    return Vec::new();
                }
                match (op, reply) {
                    (_, Reply::Refused | Reply::Undone) => {
                        settled.set(leg, true);
                        self.state = State::Cancelling { settled };
                        self.after_settle(settled)
                    }
                    (Op::Undo, Reply::Unknown) => vec![Action::Send(service, Op::Take)],
                    (Op::Take, Reply::Held) => vec![Action::Send(service, Op::Undo)],
                    (Op::Undo, Reply::Held) | (Op::Take, Reply::Unknown) => Vec::new(),
                }
            }
            Request::Start(_) | Request::Abort => Vec::new(),
        }
    }

    fn after_settle(&mut self, settled: Pair<bool>) -> Vec<Action> {
        if settled.hotel && settled.flight {
            return self.finish(Outcome::Failed);
        }
        Leg::BOTH
            .into_iter()
            .filter(|&leg| !settled.get(leg))
            .map(|leg| Action::Send(leg.service(), Op::Undo))
            .collect()
    }

    fn finish(&mut self, outcome: Outcome) -> Vec<Action> {
        self.state = State::Done(outcome);
        vec![
            Action::Persist(Stage::Done(outcome)),
            Action::Finish(outcome),
        ]
    }
}
