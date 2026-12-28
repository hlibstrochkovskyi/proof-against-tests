#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Service {
    Hotel,
    Flight,
    Card,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Op {
    Take,
    Undo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Reply {
    Held,
    Refused,
    Undone,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Outcome {
    Booked,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum CollectStatus {
    Unknown,
    Held,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum CancelStatus {
    Unknown,
    Held,
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    Unstarted,
    Collecting {
        hotel: CollectStatus,
        flight: CollectStatus,
    },
    Paying,
    Cancelling {
        hotel: CancelStatus,
        flight: CancelStatus,
    },
    Booked,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Request {
    Start(Option<State>),
    Timer,
    Recv(Service, Op, Reply),
    Abort,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Action {
    Send(Service, Op),
    Persist(State),
    Finish(Outcome),
}

impl Service {
    fn as_str(self) -> &'static str {
        match self {
            Self::Hotel => "hotel",
            Self::Flight => "flight",
            Self::Card => "card",
        }
    }

    fn parse(token: &str) -> Option<Self> {
        match token {
            "hotel" => Some(Self::Hotel),
            "flight" => Some(Self::Flight),
            "card" => Some(Self::Card),
            _ => None,
        }
    }
}

impl Op {
    fn as_str(self) -> &'static str {
        match self {
            Self::Take => "take",
            Self::Undo => "undo",
        }
    }

    fn parse(token: &str) -> Option<Self> {
        match token {
            "take" => Some(Self::Take),
            "undo" => Some(Self::Undo),
            _ => None,
        }
    }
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

impl Outcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Booked => "booked",
            Self::Failed => "failed",
        }
    }
}

impl CollectStatus {
    fn to_cancel(self) -> CancelStatus {
        match self {
            Self::Unknown => CancelStatus::Unknown,
            Self::Held => CancelStatus::Held,
        }
    }

    fn as_char(self) -> char {
        match self {
            Self::Unknown => 'u',
            Self::Held => 'h',
        }
    }

    fn parse_char(ch: char) -> Option<Self> {
        match ch {
            'u' => Some(Self::Unknown),
            'h' => Some(Self::Held),
            _ => None,
        }
    }
}

impl CancelStatus {
    fn as_char(self) -> char {
        match self {
            Self::Unknown => 'u',
            Self::Held => 'h',
            Self::Done => 'd',
        }
    }

    fn parse_char(ch: char) -> Option<Self> {
        match ch {
            'u' => Some(Self::Unknown),
            'h' => Some(Self::Held),
            'd' => Some(Self::Done),
            _ => None,
        }
    }
}

impl State {
    fn encode(self) -> String {
        match self {
            Self::Unstarted => "-".to_owned(),
            Self::Collecting { hotel, flight } => {
                format!("c:{}{}", hotel.as_char(), flight.as_char())
            }
            Self::Paying => "p".to_owned(),
            Self::Cancelling { hotel, flight } => {
                format!("x:{}{}", hotel.as_char(), flight.as_char())
            }
            Self::Booked => "b".to_owned(),
            Self::Failed => "f".to_owned(),
        }
    }

    fn decode(blob: &str) -> Option<Self> {
        if blob == "p" {
            return Some(Self::Paying);
        }
        if blob == "b" {
            return Some(Self::Booked);
        }
        if blob == "f" {
            return Some(Self::Failed);
        }
        let mut chars = blob.chars();
        let tag = chars.next()?;
        if chars.next()? != ':' {
            return None;
        }
        let h = chars.next()?;
        let f = chars.next()?;
        if chars.next().is_some() {
            return None;
        }
        match tag {
            'c' => Some(Self::Collecting {
                hotel: CollectStatus::parse_char(h)?,
                flight: CollectStatus::parse_char(f)?,
            }),
            'x' => Some(Self::Cancelling {
                hotel: CancelStatus::parse_char(h)?,
                flight: CancelStatus::parse_char(f)?,
            }),
            _ => None,
        }
    }
}

impl Request {
    fn parse(line: &str) -> Option<Self> {
        let mut parts = line.split(' ');
        let kind = parts.next()?;
        match kind {
            "start" => {
                let blob = parts.next()?;
                if parts.next().is_some() {
                    return None;
                }
                if blob == "-" {
                    Some(Self::Start(None))
                } else {
                    Some(Self::Start(Some(State::decode(blob)?)))
                }
            }
            "timer" => {
                if parts.next().is_some() {
                    return None;
                }
                Some(Self::Timer)
            }
            "abort" => {
                if parts.next().is_some() {
                    return None;
                }
                Some(Self::Abort)
            }
            "recv" => {
                let service = Service::parse(parts.next()?)?;
                let op = Op::parse(parts.next()?)?;
                let reply = Reply::parse(parts.next()?)?;
                if parts.next().is_some() {
                    return None;
                }
                Some(Self::Recv(service, op, reply))
            }
            _ => None,
        }
    }
}

impl Action {
    fn format(self) -> String {
        match self {
            Self::Send(service, op) => format!("send {} {}", service.as_str(), op.as_str()),
            Self::Persist(state) => format!("persist {}", state.encode()),
            Self::Finish(outcome) => format!("finish {}", outcome.as_str()),
        }
    }
}

fn format_actions(actions: &[Action]) -> String {
    if actions.is_empty() {
        return "-".to_owned();
    }
    actions
        .iter()
        .map(|action| action.format())
        .collect::<Vec<String>>()
        .join(";")
}

fn push_cancel_sends(actions: &mut Vec<Action>, hotel: CancelStatus, flight: CancelStatus) {
    match hotel {
        CancelStatus::Unknown => actions.push(Action::Send(Service::Hotel, Op::Take)),
        CancelStatus::Held => actions.push(Action::Send(Service::Hotel, Op::Undo)),
        CancelStatus::Done => {}
    }
    match flight {
        CancelStatus::Unknown => actions.push(Action::Send(Service::Flight, Op::Take)),
        CancelStatus::Held => actions.push(Action::Send(Service::Flight, Op::Undo)),
        CancelStatus::Done => {}
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Machine {
    state: State,
}

impl Default for Machine {
    fn default() -> Self {
        Self::new()
    }
}

impl Machine {
    pub fn new() -> Self {
        Self {
            state: State::Unstarted,
        }
    }

    pub fn answer(&mut self, line: &str) -> String {
        let Some(request) = Request::parse(line) else {
            return "-".to_owned();
        };
        let actions = self.step(request);
        format_actions(&actions)
    }

    fn step(&mut self, request: Request) -> Vec<Action> {
        match request {
            Request::Start(saved) => self.on_start(saved),
            Request::Timer => self.on_timer(),
            Request::Recv(service, op, reply) => self.on_recv(service, op, reply),
            Request::Abort => self.on_abort(),
        }
    }

    fn on_start(&mut self, saved: Option<State>) -> Vec<Action> {
        let mut actions = Vec::new();
        match saved {
            None => {
                let next = State::Collecting {
                    hotel: CollectStatus::Unknown,
                    flight: CollectStatus::Unknown,
                };
                self.state = next;
                actions.push(Action::Persist(next));
                actions.push(Action::Send(Service::Hotel, Op::Take));
                actions.push(Action::Send(Service::Flight, Op::Take));
            }
            Some(state) => {
                self.state = state;
                match state {
                    State::Unstarted => {}
                    State::Collecting { hotel, flight } => {
                        if hotel == CollectStatus::Unknown {
                            actions.push(Action::Send(Service::Hotel, Op::Take));
                        }
                        if flight == CollectStatus::Unknown {
                            actions.push(Action::Send(Service::Flight, Op::Take));
                        }
                    }
                    State::Paying => {
                        actions.push(Action::Send(Service::Card, Op::Take));
                    }
                    State::Cancelling {
                        hotel: CancelStatus::Done,
                        flight: CancelStatus::Done,
                    } => {
                        self.state = State::Failed;
                        actions.push(Action::Persist(State::Failed));
                        actions.push(Action::Finish(Outcome::Failed));
                    }
                    State::Cancelling { hotel, flight } => {
                        push_cancel_sends(&mut actions, hotel, flight);
                    }
                    State::Booked => {
                        actions.push(Action::Finish(Outcome::Booked));
                    }
                    State::Failed => {
                        actions.push(Action::Finish(Outcome::Failed));
                    }
                }
            }
        }
        actions
    }

    fn on_timer(&self) -> Vec<Action> {
        let mut actions = Vec::new();
        match self.state {
            State::Unstarted | State::Booked | State::Failed => {}
            State::Collecting { hotel, flight } => {
                if hotel == CollectStatus::Unknown {
                    actions.push(Action::Send(Service::Hotel, Op::Take));
                }
                if flight == CollectStatus::Unknown {
                    actions.push(Action::Send(Service::Flight, Op::Take));
                }
            }
            State::Paying => {
                actions.push(Action::Send(Service::Card, Op::Take));
            }
            State::Cancelling { hotel, flight } => {
                push_cancel_sends(&mut actions, hotel, flight);
            }
        }
        actions
    }

    fn on_abort(&mut self) -> Vec<Action> {
        let mut actions = Vec::new();
        match self.state {
            State::Collecting { hotel, flight } => {
                let next = State::Cancelling {
                    hotel: hotel.to_cancel(),
                    flight: flight.to_cancel(),
                };
                self.state = next;
                actions.push(Action::Persist(next));
                push_cancel_sends(&mut actions, hotel.to_cancel(), flight.to_cancel());
            }
            State::Unstarted
            | State::Paying
            | State::Cancelling { .. }
            | State::Booked
            | State::Failed => {}
        }
        actions
    }

    fn on_recv(&mut self, service: Service, _op: Op, reply: Reply) -> Vec<Action> {
        match self.state {
            State::Unstarted | State::Booked | State::Failed => Vec::new(),
            State::Collecting { hotel, flight } => {
                self.on_recv_collecting(hotel, flight, service, reply)
            }
            State::Paying => self.on_recv_paying(service, reply),
            State::Cancelling { hotel, flight } => {
                self.on_recv_cancelling(hotel, flight, service, reply)
            }
        }
    }

    fn on_recv_collecting(
        &mut self,
        hotel: CollectStatus,
        flight: CollectStatus,
        service: Service,
        reply: Reply,
    ) -> Vec<Action> {
        let mut actions = Vec::new();
        match (service, reply) {
            (Service::Hotel, Reply::Held) => {
                if hotel == CollectStatus::Held {
                    return actions;
                }
                match flight {
                    CollectStatus::Held => {
                        self.state = State::Paying;
                        actions.push(Action::Persist(State::Paying));
                        actions.push(Action::Send(Service::Card, Op::Take));
                    }
                    CollectStatus::Unknown => {
                        let next = State::Collecting {
                            hotel: CollectStatus::Held,
                            flight: CollectStatus::Unknown,
                        };
                        self.state = next;
                        actions.push(Action::Persist(next));
                    }
                }
            }
            (Service::Flight, Reply::Held) => {
                if flight == CollectStatus::Held {
                    return actions;
                }
                match hotel {
                    CollectStatus::Held => {
                        self.state = State::Paying;
                        actions.push(Action::Persist(State::Paying));
                        actions.push(Action::Send(Service::Card, Op::Take));
                    }
                    CollectStatus::Unknown => {
                        let next = State::Collecting {
                            hotel: CollectStatus::Unknown,
                            flight: CollectStatus::Held,
                        };
                        self.state = next;
                        actions.push(Action::Persist(next));
                    }
                }
            }
            (Service::Hotel, Reply::Refused | Reply::Undone) => {
                let f = flight.to_cancel();
                let next = State::Cancelling {
                    hotel: CancelStatus::Done,
                    flight: f,
                };
                self.state = next;
                actions.push(Action::Persist(next));
                push_cancel_sends(&mut actions, CancelStatus::Done, f);
            }
            (Service::Flight, Reply::Refused | Reply::Undone) => {
                let h = hotel.to_cancel();
                let next = State::Cancelling {
                    hotel: h,
                    flight: CancelStatus::Done,
                };
                self.state = next;
                actions.push(Action::Persist(next));
                push_cancel_sends(&mut actions, h, CancelStatus::Done);
            }
            (Service::Card, _) | (Service::Hotel | Service::Flight, Reply::Unknown) => {}
        }
        actions
    }

    fn on_recv_paying(&mut self, service: Service, reply: Reply) -> Vec<Action> {
        let mut actions = Vec::new();
        if service != Service::Card {
            return actions;
        }
        match reply {
            Reply::Held => {
                self.state = State::Booked;
                actions.push(Action::Persist(State::Booked));
                actions.push(Action::Finish(Outcome::Booked));
            }
            Reply::Refused | Reply::Undone => {
                let next = State::Cancelling {
                    hotel: CancelStatus::Held,
                    flight: CancelStatus::Held,
                };
                self.state = next;
                actions.push(Action::Persist(next));
                actions.push(Action::Send(Service::Hotel, Op::Undo));
                actions.push(Action::Send(Service::Flight, Op::Undo));
            }
            Reply::Unknown => {}
        }
        actions
    }

    fn on_recv_cancelling(
        &mut self,
        hotel: CancelStatus,
        flight: CancelStatus,
        service: Service,
        reply: Reply,
    ) -> Vec<Action> {
        let mut actions = Vec::new();
        let (next_h, next_f, send_undo) = match (service, reply) {
            (Service::Hotel, Reply::Held) if hotel == CancelStatus::Unknown => {
                (CancelStatus::Held, flight, Some(Service::Hotel))
            }
            (Service::Flight, Reply::Held) if flight == CancelStatus::Unknown => {
                (hotel, CancelStatus::Held, Some(Service::Flight))
            }
            (Service::Hotel, Reply::Refused | Reply::Undone) if hotel != CancelStatus::Done => {
                (CancelStatus::Done, flight, None)
            }
            (Service::Flight, Reply::Refused | Reply::Undone) if flight != CancelStatus::Done => {
                (hotel, CancelStatus::Done, None)
            }
            (Service::Hotel | Service::Flight | Service::Card, _) => return actions,
        };
        if next_h == CancelStatus::Done && next_f == CancelStatus::Done {
            self.state = State::Failed;
            actions.push(Action::Persist(State::Failed));
            actions.push(Action::Finish(Outcome::Failed));
        } else {
            let next = State::Cancelling {
                hotel: next_h,
                flight: next_f,
            };
            self.state = next;
            actions.push(Action::Persist(next));
            if let Some(svc) = send_undo {
                actions.push(Action::Send(svc, Op::Undo));
            }
        }
        actions
    }
}
