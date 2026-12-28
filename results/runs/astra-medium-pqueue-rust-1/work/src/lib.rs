use std::collections::VecDeque;
use std::num::NonZeroU32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Thread(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Operation {
    Put(NonZeroU32),
    Take,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Entry {
    owner: Thread,
    operation: Operation,
}

impl Entry {
    const PAYLOAD: u32 = 1 << 20;

    fn encode(self) -> u32 {
        let value = match self.operation {
            Operation::Put(value) => value.get(),
            Operation::Take => 0,
        };
        (self.owner.0 + 1) * Self::PAYLOAD + value
    }

    fn decode(word: u32) -> Option<Self> {
        let owner = Thread((word / Self::PAYLOAD).checked_sub(1)?);
        let operation =
            NonZeroU32::new(word % Self::PAYLOAD).map_or(Operation::Take, Operation::Put);
        Some(Self { owner, operation })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Replay {
    next: u32,
    queue: VecDeque<NonZeroU32>,
    count: u32,
    last: Option<NonZeroU32>,
}

impl Replay {
    fn apply(&mut self, me: Thread, entry: Entry) {
        let result = match entry.operation {
            Operation::Put(value) => {
                self.queue.push_back(value);
                None
            }
            Operation::Take => self.queue.pop_front(),
        };
        if entry.owner == me {
            self.count += 1;
            self.last = result;
        }
        self.next += 1;
    }

    fn result(&self) -> u32 {
        self.last.map_or(0, NonZeroU32::get)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Request {
    Start,
    Run(Operation),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Phase {
    #[default]
    Offline,
    Idle(Thread),
    Reading(Thread, Request),
    SavingPrefix(Thread, Request),
    Appending(Entry),
    Committing(Entry),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Machine {
    phase: Phase,
    log: Replay,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    fn read_next(&mut self, me: Thread, request: Request) -> String {
        self.phase = Phase::Reading(me, request);
        format!("load {}", self.log.next)
    }

    fn prefix_safe(&mut self, me: Thread, request: Request) -> String {
        match request {
            Request::Start => {
                self.phase = Phase::Idle(me);
                format!("ready {} {}", self.log.count, self.log.result())
            }
            Request::Run(operation) => {
                let entry = Entry {
                    owner: me,
                    operation,
                };
                self.phase = Phase::Appending(entry);
                format!("cas {} 0 {}", self.log.next, entry.encode())
            }
        }
    }

    pub fn answer(&mut self, line: &str) -> String {
        match self.phase {
            Phase::Offline => {
                let id = line
                    .split_whitespace()
                    .nth(1)
                    .and_then(|s| s.parse().ok())
                    .unwrap_or_default();
                self.read_next(Thread(id), Request::Start)
            }
            Phase::Idle(me) => {
                let operation = line
                    .strip_prefix("put ")
                    .and_then(|s| s.parse().ok())
                    .map_or(Operation::Take, Operation::Put);
                self.read_next(me, Request::Run(operation))
            }
            Phase::Reading(me, request) => {
                if let Some(entry) = line.parse().ok().and_then(Entry::decode) {
                    self.log.apply(me, entry);
                    self.read_next(me, request)
                } else if let Some(previous) = self.log.next.checked_sub(1) {
                    self.phase = Phase::SavingPrefix(me, request);
                    format!("save {previous}")
                } else {
                    self.prefix_safe(me, request)
                }
            }
            Phase::SavingPrefix(me, request) => self.prefix_safe(me, request),
            Phase::Appending(entry) => {
                if let Some(winner) = line.parse().ok().and_then(Entry::decode) {
                    self.log.apply(entry.owner, winner);
                    self.read_next(entry.owner, Request::Run(entry.operation))
                } else {
                    self.phase = Phase::Committing(entry);
                    format!("save {}", self.log.next)
                }
            }
            Phase::Committing(entry) => {
                self.log.apply(entry.owner, entry);
                self.phase = Phase::Idle(entry.owner);
                match entry.operation {
                    Operation::Put(_) => "done".to_owned(),
                    Operation::Take => format!("done {}", self.log.result()),
                }
            }
        }
    }
}
