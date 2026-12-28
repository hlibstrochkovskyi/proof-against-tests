use std::collections::VecDeque;

const WORDS: usize = 1024;
const MAX_VALUE: u32 = 1_000_000;
const VALUE_MASK: u32 = (1 << 20) - 1;
const THREAD_SHIFT: u32 = 20;
const THREAD_MASK: u32 = 0b111;
const OCCUPIED: u32 = 1 << 31;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ThreadId {
    T0,
    T1,
    T2,
    T3,
    T4,
}

impl ThreadId {
    const ALL: [Self; 5] = [Self::T0, Self::T1, Self::T2, Self::T3, Self::T4];

    fn number(self) -> u32 {
        match self {
            Self::T0 => 0,
            Self::T1 => 1,
            Self::T2 => 2,
            Self::T3 => 3,
            Self::T4 => 4,
        }
    }

    fn from_number(number: u32) -> Option<Self> {
        Self::ALL.into_iter().find(|id| id.number() == number)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Value(u32);

impl Value {
    fn new(raw: u32) -> Option<Self> {
        (1..=MAX_VALUE).contains(&raw).then_some(Self(raw))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Action {
    Put(Value),
    Take,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Entry {
    thread: ThreadId,
    action: Action,
}

impl Entry {
    fn encode(self) -> u32 {
        let value = match self.action {
            Action::Put(Value(value)) => value,
            Action::Take => 0,
        };
        OCCUPIED | (self.thread.number() << THREAD_SHIFT) | value
    }

    fn decode(word: u32) -> Option<Self> {
        if word & OCCUPIED == 0 {
            return None;
        }
        let thread = ThreadId::from_number((word >> THREAD_SHIFT) & THREAD_MASK)?;
        let action = Value::new(word & VALUE_MASK).map_or(Action::Take, Action::Put);
        Some(Self { thread, action })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Request {
    Start(ThreadId),
    Run(Action),
}

impl Request {
    fn parse(line: &str) -> Option<Self> {
        let mut tokens = line.split(' ');
        match tokens.next()? {
            "start" => {
                let thread = ThreadId::from_number(tokens.next()?.parse().ok()?)?;
                Some(Self::Start(thread))
            }
            "put" => {
                let value = Value::new(tokens.next()?.parse().ok()?)?;
                Some(Self::Run(Action::Put(value)))
            }
            "take" => Some(Self::Run(Action::Take)),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operation {
    Load(usize),
    Cas { word: usize, new: u32 },
    Save(usize),
}

impl Operation {
    fn print(self) -> String {
        match self {
            Self::Load(word) => format!("load {word}"),
            Self::Cas { word, new } => format!("cas {word} 0 {new}"),
            Self::Save(word) => format!("save {word}"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Log {
    entries: Vec<Entry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Past {
    count: u32,
    last: u32,
}

impl Log {
    fn end(&self) -> usize {
        self.entries.len()
    }

    fn past(&self, thread: ThreadId) -> Past {
        let mut queue = VecDeque::new();
        let mut past = Past { count: 0, last: 0 };
        for entry in &self.entries {
            let result = match entry.action {
                Action::Put(value) => {
                    queue.push_back(value);
                    0
                }
                Action::Take => queue.pop_front().map_or(0, |Value(value)| value),
            };
            if entry.thread == thread {
                past.count += 1;
                past.last = result;
            }
        }
        past
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Recovery {
    Find,
    PersistTail,
    SealEnd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Append {
    Find,
    PersistTail,
    Claim,
    PersistOwn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Phase {
    Recover(Recovery),
    Run(Action, Append),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Session {
    thread: ThreadId,
    log: Log,
}

impl Session {
    fn operation(&self, phase: Phase) -> Operation {
        let end = self.log.end();
        let tail = end.saturating_sub(1);
        match phase {
            Phase::Recover(Recovery::Find) | Phase::Run(_, Append::Find) => Operation::Load(end),
            Phase::Recover(Recovery::PersistTail) | Phase::Run(_, Append::PersistTail) => {
                Operation::Save(tail)
            }
            Phase::Recover(Recovery::SealEnd) => Operation::Save(end),
            Phase::Run(action, Append::Claim) => Operation::Cas {
                word: end,
                new: Entry {
                    thread: self.thread,
                    action,
                }
                .encode(),
            },
            Phase::Run(_, Append::PersistOwn) => Operation::Save(tail),
        }
    }

    fn learn(&mut self, word: u32) -> bool {
        match Entry::decode(word) {
            Some(entry) if self.log.end() < WORDS => {
                self.log.entries.push(entry);
                true
            }
            Some(_) | None => false,
        }
    }

    fn advance(&mut self, phase: Phase, reply: &str) -> Progress {
        let word = reply.parse::<u32>().unwrap_or(0);
        let next = match phase {
            Phase::Recover(Recovery::Find) => {
                if self.learn(word) && self.log.end() < WORDS {
                    Phase::Recover(Recovery::Find)
                } else if self.log.end() == 0 {
                    Phase::Recover(Recovery::SealEnd)
                } else {
                    Phase::Recover(Recovery::PersistTail)
                }
            }
            Phase::Recover(Recovery::PersistTail) => {
                if self.log.end() < WORDS {
                    Phase::Recover(Recovery::SealEnd)
                } else {
                    return self.ready();
                }
            }
            Phase::Recover(Recovery::SealEnd) => return self.ready(),
            Phase::Run(action, Append::Find) => {
                if self.learn(word) {
                    Phase::Run(action, Append::Find)
                } else if self.log.end() == 0 {
                    Phase::Run(action, Append::Claim)
                } else {
                    Phase::Run(action, Append::PersistTail)
                }
            }
            Phase::Run(action, Append::PersistTail) => Phase::Run(action, Append::Claim),
            Phase::Run(action, Append::Claim) => {
                if word == 0 {
                    let own = Entry {
                        thread: self.thread,
                        action,
                    };
                    self.log.entries.push(own);
                    Phase::Run(action, Append::PersistOwn)
                } else {
                    self.learn(word);
                    Phase::Run(action, Append::Find)
                }
            }
            Phase::Run(action, Append::PersistOwn) => {
                return Progress::Answer(match action {
                    Action::Put(_) => "done".to_owned(),
                    Action::Take => format!("done {}", self.log.past(self.thread).last),
                });
            }
        };
        Progress::Continue(next)
    }

    fn ready(&self) -> Progress {
        let Past { count, last } = self.log.past(self.thread);
        Progress::Answer(format!("ready {count} {last}"))
    }
}

enum Progress {
    Continue(Phase),
    Answer(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
enum State {
    #[default]
    Unstarted,
    Idle(Session),
    Busy(Session, Phase),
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
        let (state, output) = match std::mem::take(&mut self.state) {
            State::Unstarted => match Request::parse(line) {
                Some(Request::Start(thread)) => {
                    let session = Session {
                        thread,
                        log: Log::default(),
                    };
                    Self::issue(session, Phase::Recover(Recovery::Find))
                }
                Some(Request::Run(_)) | None => (State::Unstarted, "-".to_owned()),
            },
            State::Idle(session) => match Request::parse(line) {
                Some(Request::Run(action)) => {
                    Self::issue(session, Phase::Run(action, Append::Find))
                }
                Some(Request::Start(_)) | None => (State::Idle(session), "-".to_owned()),
            },
            State::Busy(mut session, phase) => match session.advance(phase, line) {
                Progress::Continue(next) => Self::issue(session, next),
                Progress::Answer(answer) => (State::Idle(session), answer),
            },
        };
        self.state = state;
        output
    }

    fn issue(session: Session, phase: Phase) -> (State, String) {
        let output = session.operation(phase).print();
        (State::Busy(session, phase), output)
    }
}
