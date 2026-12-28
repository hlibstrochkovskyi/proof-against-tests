#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Object(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Field {
    Left,
    Right,
}

impl Field {
    fn number(self) -> u8 {
        match self {
            Self::Left => 0,
            Self::Right => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct Objects(u32);

impl Objects {
    fn insert(&mut self, Object(id): Object) {
        self.0 |= 1 << id;
    }

    fn remove(&mut self, Object(id): Object) {
        self.0 &= !(1 << id);
    }

    fn except(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    fn first(self) -> Option<Object> {
        (self.0 != 0).then(|| Object(self.0.trailing_zeros()))
    }
}

const ROOTS: Objects = Objects(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct AppId(u32);

impl AppId {
    fn signal(self) -> u32 {
        32 + self.0
    }

    fn report(self) -> u32 {
        40 + self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Round {
    Reset,
    Publish,
}

impl Round {
    fn signal(self) -> &'static str {
        match self {
            Self::Reset => "1",
            Self::Publish => "2",
        }
    }

    fn from_signal(line: &str) -> Option<Self> {
        match line {
            "1" => Some(Self::Reset),
            "2" => Some(Self::Publish),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Reply {
    Unit,
    Value(Option<Object>),
}

impl Reply {
    fn done(self) -> String {
        match self {
            Self::Unit => "done".into(),
            Self::Value(None) => "done 0".into(),
            Self::Value(Some(Object(id))) => format!("done {id}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum AppStep {
    Ready,
    Read,
    Take,
    Commit(Reply),
    Poll(Reply),
    Report(Reply),
    Acknowledge(Reply),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct App {
    id: AppId,
    held: Objects,
    history: Objects,
    step: AppStep,
}

fn number(line: &str) -> u32 {
    line.parse().unwrap_or_default()
}

fn reference(line: &str) -> Option<Object> {
    let n = number(line);
    (n != 0).then_some(Object(n))
}

#[derive(Clone, Copy)]
enum Request {
    Read(Object, Field),
    Write(Object, Field, Option<Object>),
    New,
    Drop(Object),
    Rest,
}

impl Request {
    fn parse(line: &str) -> Self {
        let mut tokens = line.split_whitespace();
        let kind = tokens.next();
        let mut arg = || tokens.next().unwrap_or_default();
        let field = |token| {
            if token == "0" {
                Field::Left
            } else {
                Field::Right
            }
        };
        match kind {
            Some("read") => Self::Read(Object(number(arg())), field(arg())),
            Some("write") => Self::Write(Object(number(arg())), field(arg()), reference(arg())),
            Some("new") => Self::New,
            Some("drop") => Self::Drop(Object(number(arg()))),
            _ => Self::Rest,
        }
    }
}

impl App {
    fn poll(&mut self, reply: Reply) -> String {
        self.step = AppStep::Poll(reply);
        format!("load {}", self.id.signal())
    }

    fn acquire(&mut self, object: Object) {
        self.held.insert(object);
        self.history.insert(object);
    }

    fn request(&mut self, request: Request) -> String {
        match request {
            Request::Read(Object(id), field) => {
                self.step = AppStep::Read;
                format!("get {id} {}", field.number())
            }
            Request::Write(Object(id), field, value) => {
                self.step = AppStep::Commit(Reply::Unit);
                format!("put {id} {} {}", field.number(), value.map_or(0, |o| o.0))
            }
            Request::New => {
                self.step = AppStep::Take;
                "take".into()
            }
            Request::Drop(object) => {
                if object != Object(1) {
                    self.held.remove(object);
                }
                self.poll(Reply::Unit)
            }
            Request::Rest => self.poll(Reply::Unit),
        }
    }

    fn answer(&mut self, line: &str) -> String {
        match std::mem::replace(&mut self.step, AppStep::Ready) {
            AppStep::Ready => self.request(Request::parse(line)),
            AppStep::Read => {
                let value = reference(line);
                if let Some(object) = value {
                    self.acquire(object);
                }
                self.poll(Reply::Value(value))
            }
            AppStep::Take => {
                let object = Object(number(line));
                self.acquire(object);
                self.step = AppStep::Commit(Reply::Value(Some(object)));
                format!("store {} 1", object.0)
            }
            AppStep::Commit(reply) => self.poll(reply),
            AppStep::Poll(reply) => {
                match Round::from_signal(line) {
                    None => return reply.done(),
                    Some(Round::Reset) => self.history = self.held,
                    Some(Round::Publish) => {}
                }
                self.step = AppStep::Report(reply);
                format!("store {} {}", self.id.report(), self.history.0)
            }
            AppStep::Report(reply) => {
                self.step = AppStep::Acknowledge(reply);
                format!("store {} 0", self.id.signal())
            }
            AppStep::Acknowledge(reply) => reply.done(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Phase {
    Idle,
    Candidate(Object),
    Signal(Round, AppId),
    Check(AppId),
    Pause(AppId),
    Roots(AppId),
    Trace(Object, Field),
    Retire(Object),
    Free(Object),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Collector {
    apps: u32,
    capacity: u32,
    candidates: Objects,
    marked: Objects,
    scanned: Objects,
    phase: Phase,
}

impl Collector {
    fn issue(&mut self, phase: Phase) -> String {
        self.phase = phase;
        match phase {
            Phase::Idle => "done".into(),
            Phase::Candidate(Object(id)) => format!("load {id}"),
            Phase::Signal(round, app) => {
                format!("store {} {}", app.signal(), round.signal())
            }
            Phase::Check(app) => format!("load {}", app.signal()),
            Phase::Pause(_) => "pause".into(),
            Phase::Roots(app) => format!("load {}", app.report()),
            Phase::Trace(Object(id), field) => format!("get {id} {}", field.number()),
            Phase::Retire(Object(id)) => format!("store {id} 0"),
            Phase::Free(Object(id)) => format!("free {id}"),
        }
    }

    fn trace(&mut self) -> String {
        match self.marked.except(self.scanned).first() {
            Some(object) => self.issue(Phase::Trace(object, Field::Left)),
            None => self.issue(Phase::Signal(Round::Publish, AppId(0))),
        }
    }

    fn sweep(&mut self) -> String {
        match self.candidates.except(self.marked).first() {
            Some(object) => self.issue(Phase::Retire(object)),
            None => self.issue(Phase::Idle),
        }
    }

    fn answer(&mut self, line: &str) -> String {
        match self.phase {
            Phase::Idle => {
                self.candidates = Objects::default();
                self.marked = ROOTS;
                self.scanned = Objects::default();
                self.issue(Phase::Candidate(Object(2)))
            }
            Phase::Candidate(object) => {
                if line == "1" {
                    self.candidates.insert(object);
                }
                if object.0 == self.capacity {
                    self.issue(Phase::Signal(Round::Reset, AppId(0)))
                } else {
                    self.issue(Phase::Candidate(Object(object.0 + 1)))
                }
            }
            Phase::Signal(round, AppId(i)) => {
                if i + 1 == self.apps {
                    self.issue(Phase::Check(AppId(0)))
                } else {
                    self.issue(Phase::Signal(round, AppId(i + 1)))
                }
            }
            Phase::Check(app) => {
                if line == "0" {
                    self.issue(Phase::Roots(app))
                } else {
                    self.issue(Phase::Pause(app))
                }
            }
            Phase::Pause(app) => self.issue(Phase::Check(app)),
            Phase::Roots(AppId(i)) => {
                self.marked.0 |= number(line);
                if i + 1 < self.apps {
                    self.issue(Phase::Check(AppId(i + 1)))
                } else if self.marked == self.scanned {
                    self.sweep()
                } else {
                    self.trace()
                }
            }
            Phase::Trace(object, field) => {
                if let Some(child) = reference(line) {
                    self.marked.insert(child);
                }
                match field {
                    Field::Left => self.issue(Phase::Trace(object, Field::Right)),
                    Field::Right => {
                        self.scanned.insert(object);
                        self.trace()
                    }
                }
            }
            Phase::Retire(object) => {
                self.candidates.remove(object);
                self.issue(Phase::Free(object))
            }
            Phase::Free(_) => self.sweep(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum Machine {
    #[default]
    Start,
    Application(App),
    Collection(Collector),
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        match self {
            Self::Start => {
                let mut tokens = line.split_whitespace();
                let role = tokens.next();
                let mut arg = || number(tokens.next().unwrap_or_default());
                *self = if role == Some("app") {
                    Self::Application(App {
                        id: AppId(arg() % arg()),
                        held: ROOTS,
                        history: ROOTS,
                        step: AppStep::Ready,
                    })
                } else {
                    Self::Collection(Collector {
                        apps: arg(),
                        capacity: arg(),
                        candidates: Objects::default(),
                        marked: ROOTS,
                        scanned: Objects::default(),
                        phase: Phase::Idle,
                    })
                };
                "done".into()
            }
            Self::Application(app) => app.answer(line),
            Self::Collection(collector) => collector.answer(line),
        }
    }
}
