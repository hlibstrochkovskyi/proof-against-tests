#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Service {
    Hotel,
    Flight,
    Card,
}

const SERVICES: [Service; 3] = [Service::Hotel, Service::Flight, Service::Card];

impl Service {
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
enum Reply {
    Held,
    Refused,
    Undone,
    Unknown,
}

impl Reply {
    fn parse(word: &str) -> Option<Self> {
        match word {
            "held" => Some(Self::Held),
            "refused" => Some(Self::Refused),
            "undone" => Some(Self::Undone),
            "unknown" => Some(Self::Unknown),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seen {
    Unsent,
    Pending,
    Held,
    Done,
}

impl Seen {
    fn code(self) -> &'static str {
        match self {
            Self::Unsent => "N",
            Self::Pending => "P",
            Self::Held => "H",
            Self::Done => "D",
        }
    }

    fn decode(text: &str) -> Option<Self> {
        match text {
            "N" => Some(Self::Unsent),
            "P" => Some(Self::Pending),
            "H" => Some(Self::Held),
            "D" => Some(Self::Done),
            _ => None,
        }
    }

    fn sent(self) -> Self {
        match self {
            Self::Unsent => Self::Pending,
            Self::Pending | Self::Held | Self::Done => self,
        }
    }

    fn is_active(self) -> bool {
        match self {
            Self::Pending | Self::Held => true,
            Self::Unsent | Self::Done => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Trying,
    Paying,
    Undoing,
    Finished(Outcome),
}

impl Phase {
    fn code(self) -> &'static str {
        match self {
            Self::Trying => "T",
            Self::Paying => "P",
            Self::Undoing => "U",
            Self::Finished(Outcome::Booked) => "B",
            Self::Finished(Outcome::Failed) => "F",
        }
    }

    fn decode(text: &str) -> Option<Self> {
        match text {
            "T" => Some(Self::Trying),
            "P" => Some(Self::Paying),
            "U" => Some(Self::Undoing),
            "B" => Some(Self::Finished(Outcome::Booked)),
            "F" => Some(Self::Finished(Outcome::Failed)),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    Timer,
    Abort,
    Reply(Service, Reply),
}

enum Request<'a> {
    Start(&'a str),
    Event(Event),
}

impl<'a> Request<'a> {
    fn parse(line: &'a str) -> Option<Self> {
        let words: Vec<&str> = line.split(' ').collect();
        match words.as_slice() {
            ["start", blob] => Some(Self::Start(blob)),
            ["timer"] => Some(Self::Event(Event::Timer)),
            ["abort"] => Some(Self::Event(Event::Abort)),
            ["recv", service, op, reply] => {
                Op::parse(op)?;
                let service = Service::parse(service)?;
                let reply = Reply::parse(reply)?;
                Some(Self::Event(Event::Reply(service, reply)))
            }
            _ => None,
        }
    }
}

fn learn(seen: Seen, reply: Reply) -> Seen {
    match reply {
        Reply::Held => match seen {
            Seen::Unsent | Seen::Pending | Seen::Held => Seen::Held,
            Seen::Done => Seen::Done,
        },
        Reply::Refused | Reply::Undone => Seen::Done,
        Reply::Unknown => seen,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Booking {
    phase: Phase,
    hotel: Seen,
    flight: Seen,
    card: Seen,
}

impl Booking {
    fn fresh() -> Self {
        Self {
            phase: Phase::Trying,
            hotel: Seen::Unsent,
            flight: Seen::Unsent,
            card: Seen::Unsent,
        }
    }

    fn seen(self, service: Service) -> Seen {
        match service {
            Service::Hotel => self.hotel,
            Service::Flight => self.flight,
            Service::Card => self.card,
        }
    }

    fn with_seen(self, service: Service, seen: Seen) -> Self {
        match service {
            Service::Hotel => Self {
                hotel: seen,
                ..self
            },
            Service::Flight => Self {
                flight: seen,
                ..self
            },
            Service::Card => Self { card: seen, ..self },
        }
    }

    fn apply(self, event: Event) -> Self {
        match event {
            Event::Timer => self,
            Event::Abort => match self.phase {
                Phase::Trying => Self {
                    phase: Phase::Undoing,
                    ..self
                },
                Phase::Paying | Phase::Undoing | Phase::Finished(_) => self,
            },
            Event::Reply(service, reply) => {
                self.with_seen(service, learn(self.seen(service), reply))
            }
        }
    }

    fn settle(self) -> Self {
        let next = match self.phase {
            Phase::Trying => {
                if self.hotel == Seen::Done || self.flight == Seen::Done {
                    Some(Self {
                        phase: Phase::Undoing,
                        ..self
                    })
                } else if self.hotel == Seen::Held && self.flight == Seen::Held {
                    Some(Self {
                        phase: Phase::Paying,
                        card: Seen::Pending,
                        ..self
                    })
                } else {
                    None
                }
            }
            Phase::Paying => match self.card {
                Seen::Held => Some(Self {
                    phase: Phase::Finished(Outcome::Booked),
                    ..self
                }),
                Seen::Done => Some(Self {
                    phase: Phase::Undoing,
                    ..self
                }),
                Seen::Unsent | Seen::Pending => None,
            },
            Phase::Undoing => {
                if SERVICES
                    .iter()
                    .any(|&service| self.seen(service).is_active())
                {
                    None
                } else {
                    Some(Self {
                        phase: Phase::Finished(Outcome::Failed),
                        ..self
                    })
                }
            }
            Phase::Finished(_) => None,
        };
        match next {
            Some(booking) => booking.settle(),
            None => self,
        }
    }

    fn prepare(self) -> Self {
        match self.phase {
            Phase::Trying => Self {
                hotel: self.hotel.sent(),
                flight: self.flight.sent(),
                ..self
            },
            Phase::Paying | Phase::Undoing | Phase::Finished(_) => self,
        }
    }

    fn sends(self) -> Vec<(Service, Op)> {
        match self.phase {
            Phase::Trying => [Service::Hotel, Service::Flight]
                .into_iter()
                .filter(|&service| self.seen(service) == Seen::Pending)
                .map(|service| (service, Op::Take))
                .collect(),
            Phase::Paying => {
                if self.card == Seen::Pending {
                    vec![(Service::Card, Op::Take)]
                } else {
                    Vec::new()
                }
            }
            Phase::Undoing => SERVICES
                .iter()
                .filter_map(|&service| match self.seen(service) {
                    Seen::Pending => Some((service, Op::Take)),
                    Seen::Held => Some((service, Op::Undo)),
                    Seen::Unsent | Seen::Done => None,
                })
                .collect(),
            Phase::Finished(_) => Vec::new(),
        }
    }

    fn encode(self) -> String {
        format!(
            "{},{},{},{}",
            self.phase.code(),
            self.hotel.code(),
            self.flight.code(),
            self.card.code()
        )
    }

    fn decode(text: &str) -> Option<Self> {
        let mut parts = text.split(',');
        let phase = Phase::decode(parts.next()?)?;
        let hotel = Seen::decode(parts.next()?)?;
        let flight = Seen::decode(parts.next()?)?;
        let card = Seen::decode(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            phase,
            hotel,
            flight,
            card,
        })
    }
}

fn render(before: Booking, after: Booking) -> String {
    let mut actions = Vec::new();
    if after != before {
        let blob = after.encode();
        actions.push(format!("persist {blob}"));
    }
    for (service, op) in after.sends() {
        let (service, op) = (service.name(), op.name());
        actions.push(format!("send {service} {op}"));
    }
    if let Phase::Finished(outcome) = after.phase {
        let outcome = outcome.name();
        actions.push(format!("finish {outcome}"));
    }
    if actions.is_empty() {
        "-".to_owned()
    } else {
        actions.join(";")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Machine {
    booking: Booking,
}

impl Default for Machine {
    fn default() -> Self {
        Self::new()
    }
}

impl Machine {
    pub fn new() -> Self {
        Self {
            booking: Booking::fresh(),
        }
    }

    pub fn answer(&mut self, line: &str) -> String {
        let (before, after) = match Request::parse(line) {
            Some(Request::Start(blob)) => {
                let restored = Booking::decode(blob).unwrap_or_else(Booking::fresh);
                (restored, restored)
            }
            Some(Request::Event(event)) => {
                let current = self.booking;
                (current, current.apply(event))
            }
            None => return "-".to_owned(),
        };
        let after = after.settle().prepare();
        self.booking = after;
        render(before, after)
    }
}
