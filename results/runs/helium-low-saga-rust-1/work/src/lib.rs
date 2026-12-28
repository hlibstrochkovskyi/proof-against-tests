#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Service {
    Hotel,
    Flight,
    Card,
}

impl Service {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Reply {
    Held,
    Refused,
    Undone,
    Unknown,
}

impl Reply {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "held" => Some(Self::Held),
            "refused" => Some(Self::Refused),
            "undone" => Some(Self::Undone),
            "unknown" => Some(Self::Unknown),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum SvcState {
    #[default]
    NeverSent,
    Taking,
    Held,
    Refused,
    Undone,
}

impl SvcState {
    fn is_safe_for_fail(self) -> bool {
        matches!(self, Self::NeverSent | Self::Refused | Self::Undone)
    }

    fn to_char(self) -> char {
        match self {
            Self::NeverSent => 'N',
            Self::Taking => 'T',
            Self::Held => 'H',
            Self::Refused => 'R',
            Self::Undone => 'U',
        }
    }

    fn from_char(c: char) -> Option<Self> {
        match c {
            'N' => Some(Self::NeverSent),
            'T' => Some(Self::Taking),
            'H' => Some(Self::Held),
            'R' => Some(Self::Refused),
            'U' => Some(Self::Undone),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Phase {
    #[default]
    Booking,
    RollingBack,
    FinishedBooked,
    FinishedFailed,
}

impl Phase {
    fn to_char(self) -> char {
        match self {
            Self::Booking => 'B',
            Self::RollingBack => 'R',
            Self::FinishedBooked => 'K',
            Self::FinishedFailed => 'F',
        }
    }

    fn from_char(c: char) -> Option<Self> {
        match c {
            'B' => Some(Self::Booking),
            'R' => Some(Self::RollingBack),
            'K' => Some(Self::FinishedBooked),
            'F' => Some(Self::FinishedFailed),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct State {
    phase: Phase,
    hotel: SvcState,
    flight: SvcState,
    card: SvcState,
}

impl State {
    fn get(self, svc: Service) -> SvcState {
        match svc {
            Service::Hotel => self.hotel,
            Service::Flight => self.flight,
            Service::Card => self.card,
        }
    }

    fn set(&mut self, svc: Service, val: SvcState) {
        match svc {
            Service::Hotel => self.hotel = val,
            Service::Flight => self.flight = val,
            Service::Card => self.card = val,
        }
    }

    fn encode(self) -> String {
        let mut s = String::with_capacity(4);
        s.push(self.phase.to_char());
        s.push(self.hotel.to_char());
        s.push(self.flight.to_char());
        s.push(self.card.to_char());
        s
    }

    fn decode(blob: &str) -> Self {
        if blob == "-" {
            return Self::default();
        }
        let mut chars = blob.chars();
        let (Some(p), Some(h), Some(f), Some(c)) =
            (chars.next(), chars.next(), chars.next(), chars.next())
        else {
            return Self::default();
        };
        if chars.next().is_some() {
            return Self::default();
        }
        match (
            Phase::from_char(p),
            SvcState::from_char(h),
            SvcState::from_char(f),
            SvcState::from_char(c),
        ) {
            (Some(phase), Some(hotel), Some(flight), Some(card)) => Self {
                phase,
                hotel,
                flight,
                card,
            },
            _ => Self::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Request {
    Start,
    Timer,
    Recv(Service, Op, Reply),
    Abort,
}

fn parse_request(line: &str) -> Option<(Request, &str)> {
    let mut parts = line.split_ascii_whitespace();
    let kind = parts.next()?;
    match kind {
        "start" => {
            let blob = parts.next()?;
            Some((Request::Start, blob))
        }
        "timer" => Some((Request::Timer, "")),
        "abort" => Some((Request::Abort, "")),
        "recv" => {
            let svc = Service::parse(parts.next()?)?;
            let op = Op::parse(parts.next()?)?;
            let reply = Reply::parse(parts.next()?)?;
            Some((Request::Recv(svc, op, reply), ""))
        }
        _ => None,
    }
}

enum Action {
    Send(Service, Op),
    Persist(State),
    FinishBooked,
    FinishFailed,
}

impl Action {
    fn format(&self) -> String {
        match *self {
            Self::Send(svc, op) => format!("send {} {}", svc.as_str(), op.as_str()),
            Self::Persist(state) => format!("persist {}", state.encode()),
            Self::FinishBooked => "finish booked".to_owned(),
            Self::FinishFailed => "finish failed".to_owned(),
        }
    }
}

fn format_actions(actions: &[Action]) -> String {
    if actions.is_empty() {
        "-".to_owned()
    } else {
        actions
            .iter()
            .map(Action::format)
            .collect::<Vec<_>>()
            .join(";")
    }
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
        let Some((req, blob)) = parse_request(line) else {
            return "-".to_owned();
        };

        let mut actions = Vec::new();
        let (prev, req) = match req {
            Request::Start => {
                let decoded = State::decode(blob);
                self.state = decoded;
                (decoded, req)
            }
            Request::Timer | Request::Abort | Request::Recv(..) => (self.state, req),
        };

        match req {
            Request::Start => {
                self.drive(&mut actions, false);
            }
            Request::Timer => {
                self.drive(&mut actions, true);
            }
            Request::Abort => {
                if self.state.phase == Phase::Booking && self.state.card == SvcState::NeverSent {
                    self.state.phase = Phase::RollingBack;
                }
                self.drive(&mut actions, true);
            }
            Request::Recv(svc, _op, reply) => {
                self.apply_reply(svc, reply);
                self.drive(&mut actions, self.state != prev);
            }
        }

        if self.state == prev {
            format_actions(&actions)
        } else {
            let mut out = Vec::with_capacity(actions.len() + 1);
            out.push(Action::Persist(self.state));
            out.extend(actions);
            format_actions(&out)
        }
    }

    fn apply_reply(&mut self, svc: Service, reply: Reply) {
        let cur = self.state.get(svc);
        let next = match reply {
            Reply::Held => match cur {
                SvcState::NeverSent | SvcState::Taking | SvcState::Held => SvcState::Held,
                SvcState::Refused => SvcState::Refused,
                SvcState::Undone => SvcState::Undone,
            },
            Reply::Refused => SvcState::Refused,
            Reply::Undone => SvcState::Undone,
            Reply::Unknown => cur,
        };
        self.state.set(svc, next);
    }

    fn drive(&mut self, actions: &mut Vec<Action>, is_timer: bool) {
        match self.state.phase {
            Phase::FinishedBooked => {
                actions.push(Action::FinishBooked);
            }
            Phase::FinishedFailed => {
                actions.push(Action::FinishFailed);
            }
            Phase::Booking => {
                if self.state.hotel == SvcState::Refused
                    || self.state.flight == SvcState::Refused
                    || self.state.card == SvcState::Refused
                    || self.state.hotel == SvcState::Undone
                    || self.state.flight == SvcState::Undone
                    || self.state.card == SvcState::Undone
                {
                    self.state.phase = Phase::RollingBack;
                    self.drive_rollback(actions, true);
                    return;
                }

                if self.state.hotel == SvcState::Held
                    && self.state.flight == SvcState::Held
                    && self.state.card == SvcState::Held
                {
                    self.state.phase = Phase::FinishedBooked;
                    actions.push(Action::FinishBooked);
                    return;
                }

                let mut sent_any = false;
                if self.state.hotel == SvcState::NeverSent {
                    self.state.hotel = SvcState::Taking;
                    actions.push(Action::Send(Service::Hotel, Op::Take));
                    sent_any = true;
                } else if is_timer && self.state.hotel == SvcState::Taking {
                    actions.push(Action::Send(Service::Hotel, Op::Take));
                    sent_any = true;
                }

                if self.state.flight == SvcState::NeverSent {
                    self.state.flight = SvcState::Taking;
                    actions.push(Action::Send(Service::Flight, Op::Take));
                    sent_any = true;
                } else if is_timer && self.state.flight == SvcState::Taking {
                    actions.push(Action::Send(Service::Flight, Op::Take));
                    sent_any = true;
                }

                if !sent_any
                    && self.state.hotel == SvcState::Held
                    && self.state.flight == SvcState::Held
                {
                    if self.state.card == SvcState::NeverSent {
                        self.state.card = SvcState::Taking;
                        actions.push(Action::Send(Service::Card, Op::Take));
                    } else if is_timer && self.state.card == SvcState::Taking {
                        actions.push(Action::Send(Service::Card, Op::Take));
                    }
                }
            }
            Phase::RollingBack => {
                self.drive_rollback(actions, is_timer);
            }
        }
    }

    fn drive_rollback(&mut self, actions: &mut Vec<Action>, send_now: bool) {
        if self.state.hotel.is_safe_for_fail()
            && self.state.flight.is_safe_for_fail()
            && self.state.card.is_safe_for_fail()
        {
            self.state.phase = Phase::FinishedFailed;
            actions.push(Action::FinishFailed);
            return;
        }

        if !self.state.card.is_safe_for_fail() {
            if send_now {
                match self.state.card {
                    SvcState::Taking => actions.push(Action::Send(Service::Card, Op::Take)),
                    SvcState::Held => actions.push(Action::Send(Service::Card, Op::Undo)),
                    SvcState::NeverSent | SvcState::Refused | SvcState::Undone => {}
                }
            }
            return;
        }

        if send_now {
            match self.state.hotel {
                SvcState::Taking => actions.push(Action::Send(Service::Hotel, Op::Take)),
                SvcState::Held => actions.push(Action::Send(Service::Hotel, Op::Undo)),
                SvcState::NeverSent | SvcState::Refused | SvcState::Undone => {}
            }
            match self.state.flight {
                SvcState::Taking => actions.push(Action::Send(Service::Flight, Op::Take)),
                SvcState::Held => actions.push(Action::Send(Service::Flight, Op::Undo)),
                SvcState::NeverSent | SvcState::Refused | SvcState::Undone => {}
            }
        }
    }
}
