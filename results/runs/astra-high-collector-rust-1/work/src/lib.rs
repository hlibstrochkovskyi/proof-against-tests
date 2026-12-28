use std::fmt;
use std::str::SplitWhitespace;

const PHASE_WORD: u8 = 0;
const ROOT: Object = Object(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Object(u8);

impl Object {
    fn parse(token: &str) -> Option<Self> {
        match token.parse().ok()? {
            id @ 1..=16 => Some(Self(id)),
            _ => None,
        }
    }

    fn allocation_word(self) -> u8 {
        8 + self.0
    }

    fn bit(self) -> u32 {
        1 << self.0
    }
}

impl fmt::Display for Object {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
struct Objects(u32);

impl Objects {
    fn insert(&mut self, object: Object) {
        self.0 |= object.bit();
    }

    fn remove(&mut self, object: Object) {
        if object != ROOT {
            self.0 &= !object.bit();
        }
    }

    fn contains(self, object: Object) -> bool {
        self.0 & object.bit() != 0
    }

    fn include(&mut self, others: Self) {
        self.0 |= others.0;
    }

    fn from_field(token: &str) -> Self {
        Self(Object::parse(token).map_or(0, Object::bit))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct AppId(u8);

impl AppId {
    fn report_word(self) -> u8 {
        self.0 + 1
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Phase {
    Open,
    Close,
}

impl Phase {
    fn parse(token: &str) -> Self {
        match token {
            "1" => Self::Open,
            "0" => Self::Close,
            _ => unreachable!(),
        }
    }

    fn value(self) -> u32 {
        match self {
            Self::Open => 1,
            Self::Close => 0,
        }
    }
}

enum Report {
    Recording,
    Roots(Objects),
}

impl Report {
    const RECORDING: u32 = 1;

    fn parse(token: &str) -> Self {
        match token.parse() {
            Ok(Self::RECORDING) => Self::Recording,
            Ok(mask) => Self::Roots(Objects(mask)),
            Err(_) => unreachable!(),
        }
    }

    fn value(self) -> u32 {
        match self {
            Self::Recording => Self::RECORDING,
            Self::Roots(objects) => objects.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Field {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Slot(Object, Field);

impl Slot {
    fn parse(words: &mut SplitWhitespace<'_>) -> Option<Self> {
        let object = Object::parse(words.next()?)?;
        let field = match words.next()? {
            "0" => Field::Left,
            "1" => Field::Right,
            _ => return None,
        };
        Some(Self(object, field))
    }
}

impl fmt::Display for Slot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let index = match self.1 {
            Field::Left => 0,
            Field::Right => 1,
        };
        write!(f, "{} {index}", self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Request {
    Rest,
    New,
    Drop(Object),
    Read(Slot),
    Write(Slot, Option<Object>),
}

impl Request {
    fn parse(line: &str) -> Option<Self> {
        let mut words = line.split_whitespace();
        match words.next()? {
            "rest" => Some(Self::Rest),
            "new" => Some(Self::New),
            "drop" => Some(Self::Drop(Object::parse(words.next()?)?)),
            "read" => Some(Self::Read(Slot::parse(&mut words)?)),
            "write" => Some(Self::Write(
                Slot::parse(&mut words)?,
                Object::parse(words.next()?),
            )),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum AppStep {
    Ready,
    CheckPhase(Request),
    Report(Request),
    Reading,
    Writing,
    Taking,
    Publish(Object),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum History {
    Idle,
    Recording(Objects),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct App {
    id: AppId,
    held: Objects,
    history: History,
    step: AppStep,
}

impl App {
    fn acquire(&mut self, object: Object) {
        self.held.insert(object);
        if let History::Recording(seen) = &mut self.history {
            seen.insert(object);
        }
    }

    fn execute(&mut self, request: Request) -> String {
        match request {
            Request::Rest => self.finish(),
            Request::Drop(object) => {
                self.held.remove(object);
                self.finish()
            }
            Request::Read(slot) => {
                self.step = AppStep::Reading;
                format!("get {slot}")
            }
            Request::Write(slot, value) => {
                self.step = AppStep::Writing;
                format!("put {slot} {}", value.map_or(0, |o| o.0))
            }
            Request::New => {
                self.step = AppStep::Taking;
                "take".into()
            }
        }
    }

    fn finish(&mut self) -> String {
        self.step = AppStep::Ready;
        "done".into()
    }

    fn check_phase(&mut self, request: Request, phase: Phase) -> String {
        let report = match (self.history, phase) {
            (History::Idle, Phase::Open) => {
                self.history = History::Recording(self.held);
                Report::Recording
            }
            (History::Recording(seen), Phase::Close) => {
                self.history = History::Idle;
                Report::Roots(seen)
            }
            (History::Idle, Phase::Close) | (History::Recording(_), Phase::Open) => {
                return self.execute(request);
            }
        };
        self.step = AppStep::Report(request);
        format!("store {} {}", self.id.report_word(), report.value())
    }

    fn answer(&mut self, line: &str) -> String {
        match self.step {
            AppStep::Ready => {
                let Some(request) = Request::parse(line) else {
                    unreachable!()
                };
                self.step = AppStep::CheckPhase(request);
                format!("load {PHASE_WORD}")
            }
            AppStep::CheckPhase(request) => self.check_phase(request, Phase::parse(line)),
            AppStep::Report(request) => self.execute(request),
            AppStep::Writing => self.finish(),
            AppStep::Reading => {
                if let Some(object) = Object::parse(line) {
                    self.acquire(object);
                }
                self.step = AppStep::Ready;
                format!("done {line}")
            }
            AppStep::Taking => {
                let Some(object) = Object::parse(line) else {
                    unreachable!()
                };
                self.acquire(object);
                self.step = AppStep::Publish(object);
                format!("store {} 1", object.allocation_word())
            }
            AppStep::Publish(object) => {
                self.step = AppStep::Ready;
                format!("done {object}")
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum CollectorStep {
    Ready,
    Announce(Phase),
    Poll(Phase, AppId),
    Pause(Phase, AppId),
    CheckAllocated(Object),
    ReadLeft(Object),
    ReadRight(Object, Objects),
    Retire(Object),
    Free,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Collector {
    apps: u8,
    last: Object,
    step: CollectorStep,
    graph: Vec<(Object, Objects)>,
    marked: Objects,
}

impl Collector {
    fn announce(&mut self, phase: Phase) -> String {
        self.step = CollectorStep::Announce(phase);
        format!("store {PHASE_WORD} {}", phase.value())
    }

    fn poll(&mut self, phase: Phase, id: AppId) -> String {
        self.step = CollectorStep::Poll(phase, id);
        format!("load {}", id.report_word())
    }

    fn receive(&mut self, phase: Phase, id: AppId, report: Report) -> String {
        match (phase, report) {
            (Phase::Open, Report::Recording) => {}
            (Phase::Close, Report::Roots(roots)) => self.marked.include(roots),
            (Phase::Open, Report::Roots(_)) | (Phase::Close, Report::Recording) => {
                self.step = CollectorStep::Pause(phase, id);
                return "pause".into();
            }
        }
        let next = id.0 + 1;
        if next < self.apps {
            return self.poll(phase, AppId(next));
        }
        match phase {
            Phase::Open => self.read_left(ROOT),
            Phase::Close => self.trace(),
        }
    }

    fn read_left(&mut self, object: Object) -> String {
        self.step = CollectorStep::ReadLeft(object);
        format!("get {}", Slot(object, Field::Left))
    }

    fn advance(&mut self, object: Object) -> String {
        if object == self.last {
            return self.announce(Phase::Close);
        }
        let next = Object(object.0 + 1);
        self.step = CollectorStep::CheckAllocated(next);
        format!("load {}", next.allocation_word())
    }

    fn trace(&mut self) -> String {
        loop {
            let previous = self.marked;
            for &(source, children) in &self.graph {
                if self.marked.contains(source) {
                    self.marked.include(children);
                }
            }
            if self.marked == previous {
                break;
            }
        }
        self.sweep()
    }

    fn sweep(&mut self) -> String {
        while let Some((object, _)) = self.graph.pop() {
            if !self.marked.contains(object) {
                self.step = CollectorStep::Retire(object);
                return format!("store {} 0", object.allocation_word());
            }
        }
        self.step = CollectorStep::Ready;
        "done".into()
    }

    fn answer(&mut self, line: &str) -> String {
        match self.step {
            CollectorStep::Ready => {
                self.marked = Objects(ROOT.bit());
                self.announce(Phase::Open)
            }
            CollectorStep::Announce(phase) => self.poll(phase, AppId(0)),
            CollectorStep::Poll(phase, id) => self.receive(phase, id, Report::parse(line)),
            CollectorStep::Pause(phase, id) => self.poll(phase, id),
            CollectorStep::CheckAllocated(object) => {
                if line == "1" {
                    self.read_left(object)
                } else {
                    self.advance(object)
                }
            }
            CollectorStep::ReadLeft(object) => {
                self.step = CollectorStep::ReadRight(object, Objects::from_field(line));
                format!("get {}", Slot(object, Field::Right))
            }
            CollectorStep::ReadRight(object, mut children) => {
                children.include(Objects::from_field(line));
                self.graph.push((object, children));
                self.advance(object)
            }
            CollectorStep::Retire(object) => {
                self.step = CollectorStep::Free;
                format!("free {object}")
            }
            CollectorStep::Free => self.sweep(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
enum Role {
    #[default]
    Unassigned,
    Mutator(App),
    Collector(Collector),
}

impl Role {
    fn parse(line: &str) -> Option<Self> {
        let mut words = line.split_whitespace();
        match words.next()? {
            "app" => {
                let id = words.next()?.parse::<u8>().ok()?;
                let count = words.next()?.parse::<u8>().ok()?;
                Some(Self::Mutator(App {
                    id: AppId(id % count),
                    held: Objects(ROOT.bit()),
                    history: History::Idle,
                    step: AppStep::Ready,
                }))
            }
            "collector" => Some(Self::Collector(Collector {
                apps: words.next()?.parse().ok()?,
                last: Object::parse(words.next()?)?,
                step: CollectorStep::Ready,
                graph: Vec::new(),
                marked: Objects::default(),
            })),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Machine {
    role: Role,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        match &mut self.role {
            Role::Unassigned => {
                let Some(role) = Role::parse(line) else {
                    unreachable!()
                };
                self.role = role;
                "done".into()
            }
            Role::Mutator(app) => app.answer(line),
            Role::Collector(collector) => collector.answer(line),
        }
    }
}
