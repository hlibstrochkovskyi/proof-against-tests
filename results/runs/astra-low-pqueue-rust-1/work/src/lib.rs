use std::{collections::VecDeque, num::NonZeroU32};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Owner(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Request {
    Put(NonZeroU32),
    Take,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Entry {
    owner: Owner,
    request: Request,
}

impl Entry {
    const BASE: u32 = 1 << 20;

    fn encode(self) -> u32 {
        (self.owner.0 + 1) * Self::BASE
            + match self.request {
                Request::Put(value) => value.get(),
                Request::Take => 0,
            }
    }

    fn decode(word: u32) -> Option<Self> {
        let owner = Owner((word / Self::BASE).checked_sub(1)?);
        let request = NonZeroU32::new(word % Self::BASE).map_or(Request::Take, Request::Put);
        Some(Self { owner, request })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Scan {
    Recover,
    Append(Request),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Phase {
    #[default]
    Boot,
    Idle,
    Reading(Scan),
    SavingPredecessor(Scan),
    Publishing(Request),
    SavingEntry(Request),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Prefix {
    length: u32,
    queue: VecDeque<NonZeroU32>,
    count: u32,
    last: u32,
}

impl Prefix {
    fn replay(&mut self, entry: Entry, me: Owner) {
        let result = match entry.request {
            Request::Put(value) => {
                self.queue.push_back(value);
                0
            }
            Request::Take => self.queue.pop_front().map_or(0, NonZeroU32::get),
        };
        if entry.owner == me {
            self.count += 1;
            self.last = result;
        }
        self.length += 1;
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Machine {
    me: Owner,
    prefix: Prefix,
    phase: Phase,
}

impl Default for Machine {
    fn default() -> Self {
        Self {
            me: Owner(0),
            prefix: Prefix::default(),
            phase: Phase::Boot,
        }
    }
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    fn scan(&mut self, goal: Scan) -> String {
        self.phase = Phase::Reading(goal);
        format!("load {}", self.prefix.length)
    }

    fn publish(&mut self, request: Request) -> String {
        self.phase = Phase::Publishing(request);
        let word = Entry {
            owner: self.me,
            request,
        }
        .encode();
        format!("cas {} 0 {word}", self.prefix.length)
    }

    fn after_scan(&mut self, goal: Scan) -> String {
        match goal {
            Scan::Recover => {
                self.phase = Phase::Idle;
                format!("ready {} {}", self.prefix.count, self.prefix.last)
            }
            Scan::Append(request) => self.publish(request),
        }
    }

    pub fn answer(&mut self, line: &str) -> String {
        match self.phase {
            Phase::Boot => {
                let id = line
                    .split_whitespace()
                    .nth(1)
                    .and_then(|s| s.parse().ok())
                    .unwrap_or_default();
                self.me = Owner(id);
                self.scan(Scan::Recover)
            }
            Phase::Idle => {
                let request = line
                    .strip_prefix("put ")
                    .and_then(|s| s.parse().ok())
                    .map_or(Request::Take, Request::Put);
                self.scan(Scan::Append(request))
            }
            Phase::Reading(goal) => {
                if let Some(entry) = Entry::decode(line.parse().unwrap_or_default()) {
                    self.prefix.replay(entry, self.me);
                    return self.scan(goal);
                }
                if let Some(previous) = self.prefix.length.checked_sub(1) {
                    self.phase = Phase::SavingPredecessor(goal);
                    format!("save {previous}")
                } else {
                    self.after_scan(goal)
                }
            }
            Phase::SavingPredecessor(goal) => self.after_scan(goal),
            Phase::Publishing(request) => {
                if let Some(winner) = Entry::decode(line.parse().unwrap_or_default()) {
                    self.prefix.replay(winner, self.me);
                    self.scan(Scan::Append(request))
                } else {
                    self.phase = Phase::SavingEntry(request);
                    format!("save {}", self.prefix.length)
                }
            }
            Phase::SavingEntry(request) => {
                self.prefix.replay(
                    Entry {
                        owner: self.me,
                        request,
                    },
                    self.me,
                );
                self.phase = Phase::Idle;
                match request {
                    Request::Put(_) => "done".into(),
                    Request::Take => format!("done {}", self.prefix.last),
                }
            }
        }
    }
}
