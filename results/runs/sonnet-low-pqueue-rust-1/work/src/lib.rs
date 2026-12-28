use std::collections::VecDeque;

const WORDS: u16 = 1024;
const VALUE_BITS: u32 = 20;
const MAX_VALUE: u32 = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Value(u32);

impl Value {
    fn new(raw: u32) -> Option<Self> {
        (1..=MAX_VALUE).contains(&raw).then_some(Self(raw))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Thread(u8);

impl Thread {
    fn new(raw: u32) -> Option<Self> {
        u8::try_from(raw).ok().filter(|&id| id <= 4).map(Self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Op {
    Put(Value),
    Take,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Entry {
    thread: Thread,
    op: Op,
}

impl Entry {
    fn encode(self) -> u32 {
        let value = match self.op {
            Op::Put(Value(value)) => value,
            Op::Take => 0,
        };
        (u32::from(self.thread.0) + 1) << VALUE_BITS | value
    }

    fn decode(word: u32) -> Option<Self> {
        let thread = Thread::new((word >> VALUE_BITS).checked_sub(1)?)?;
        let op = match word & ((1 << VALUE_BITS) - 1) {
            0 => Op::Take,
            raw => Op::Put(Value::new(raw)?),
        };
        Some(Self { thread, op })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Outcome {
    Put,
    Took(Option<Value>),
}

impl Outcome {
    fn number(self) -> u32 {
        match self {
            Self::Put | Self::Took(None) => 0,
            Self::Took(Some(Value(value))) => value,
        }
    }

    fn line(self) -> String {
        match self {
            Self::Put => "done".to_owned(),
            Self::Took(_) => format!("done {}", self.number()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Job {
    Start,
    Request(Op),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Request {
    Start(Thread),
    Run(Op),
}

impl Request {
    fn parse(line: &str) -> Option<Self> {
        let mut tokens = line.split(' ');
        match tokens.next()? {
            "start" => Thread::new(tokens.next()?.parse().ok()?).map(Self::Start),
            "put" => Value::new(tokens.next()?.parse().ok()?).map(|v| Self::Run(Op::Put(v))),
            "take" => Some(Self::Run(Op::Take)),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct View {
    thread: Thread,
    read: u16,
    durable: u16,
    queue: VecDeque<Value>,
    count: u32,
    last: u32,
}

impl View {
    fn new(thread: Thread) -> Self {
        Self {
            thread,
            read: 0,
            durable: 0,
            queue: VecDeque::new(),
            count: 0,
            last: 0,
        }
    }

    fn apply(&mut self, entry: Entry) -> Outcome {
        let outcome = match entry.op {
            Op::Put(value) => {
                self.queue.push_back(value);
                Outcome::Put
            }
            Op::Take => Outcome::Took(self.queue.pop_front()),
        };
        if entry.thread == self.thread {
            self.count += 1;
            self.last = outcome.number();
        }
        self.read += 1;
        outcome
    }

    fn load_next(&self, job: Job) -> (Phase, String) {
        if self.read < WORDS {
            (Phase::Loading(job), format!("load {}", self.read))
        } else {
            halt()
        }
    }

    fn proceed(&self, job: Job) -> (Phase, String) {
        match job {
            Job::Start => (Phase::Idle, format!("ready {} {}", self.count, self.last)),
            Job::Request(op) if self.read < WORDS => {
                let entry = Entry {
                    thread: self.thread,
                    op,
                };
                let line = format!("cas {} 0 {}", self.read, entry.encode());
                (Phase::Appending(op), line)
            }
            Job::Request(_) => halt(),
        }
    }

    fn step(&mut self, phase: Phase, line: &str) -> (Phase, String) {
        match phase {
            Phase::Idle => match Request::parse(line) {
                Some(Request::Run(op)) => self.load_next(Job::Request(op)),
                Some(Request::Start(_)) | None => halt(),
            },
            Phase::Loading(job) => match line.parse::<u32>() {
                Ok(0) if self.durable < self.read => {
                    (Phase::Securing(job), format!("save {}", self.read - 1))
                }
                Ok(0) => self.proceed(job),
                Ok(word) => match Entry::decode(word) {
                    Some(entry) => {
                        self.apply(entry);
                        self.load_next(job)
                    }
                    None => halt(),
                },
                Err(_) => halt(),
            },
            Phase::Securing(job) => {
                self.durable = self.read;
                self.proceed(job)
            }
            Phase::Appending(op) => match line.parse::<u32>() {
                Ok(0) => {
                    let slot = self.read;
                    let outcome = self.apply(Entry {
                        thread: self.thread,
                        op,
                    });
                    (Phase::Sealing(outcome), format!("save {slot}"))
                }
                Ok(word) => match Entry::decode(word) {
                    Some(entry) => {
                        self.apply(entry);
                        self.load_next(Job::Request(op))
                    }
                    None => halt(),
                },
                Err(_) => halt(),
            },
            Phase::Sealing(outcome) => {
                self.durable = self.read;
                (Phase::Idle, outcome.line())
            }
            Phase::Halted => halt(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Phase {
    Idle,
    Loading(Job),
    Securing(Job),
    Appending(Op),
    Sealing(Outcome),
    Halted,
}

fn halt() -> (Phase, String) {
    (Phase::Halted, "halted".to_owned())
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
enum State {
    #[default]
    Fresh,
    Running(View, Phase),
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
        match &mut self.state {
            State::Fresh => {
                let Some(Request::Start(thread)) = Request::parse(line) else {
                    return halt().1;
                };
                let view = View::new(thread);
                let (phase, reply) = view.load_next(Job::Start);
                self.state = State::Running(view, phase);
                reply
            }
            State::Running(view, phase) => {
                let (next, reply) = view.step(*phase, line);
                *phase = next;
                reply
            }
        }
    }
}
