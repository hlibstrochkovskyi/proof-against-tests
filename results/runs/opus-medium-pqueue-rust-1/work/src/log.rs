use std::collections::VecDeque;
use std::fmt;

const MARK: u32 = 1 << 31;
const VALUE_BITS: u32 = 20;
const VALUE_MASK: u32 = (1 << VALUE_BITS) - 1;
const MAX_VALUE: u32 = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ThreadId(u8);

impl ThreadId {
    pub fn parse(token: &str) -> Option<Self> {
        token.parse().ok().map(Self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Value(u32);

impl Value {
    pub fn new(raw: u32) -> Option<Self> {
        (1..=MAX_VALUE).contains(&raw).then_some(Self(raw))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Request {
    Put(Value),
    Take,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Outcome {
    Put,
    Took(Value),
    FoundEmpty,
}

impl Outcome {
    pub fn code(self) -> u32 {
        match self {
            Self::Took(Value(raw)) => raw,
            Self::Put | Self::FoundEmpty => 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Entry {
    pub thread: ThreadId,
    pub request: Request,
}

impl Entry {
    pub fn encode(self) -> u32 {
        let value = match self.request {
            Request::Put(Value(raw)) => raw,
            Request::Take => 0,
        };
        MARK | (u32::from(self.thread.0) << VALUE_BITS) | value
    }

    pub fn decode(word: u32) -> Option<Self> {
        if word & MARK == 0 {
            return None;
        }
        let thread = u8::try_from((word ^ MARK) >> VALUE_BITS).ok()?;
        let request = Value::new(word & VALUE_MASK).map_or(Request::Take, Request::Put);
        Some(Self {
            thread: ThreadId(thread),
            request,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Slot(u16);

impl Slot {
    fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }

    fn previous(self) -> Option<Self> {
        self.0.checked_sub(1).map(Self)
    }
}

impl fmt::Display for Slot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Replica {
    me: ThreadId,
    tail: Slot,
    queue: VecDeque<Value>,
    my_count: u32,
    my_last: Option<Outcome>,
}

impl Replica {
    pub fn new(me: ThreadId) -> Self {
        Self {
            me,
            tail: Slot(0),
            queue: VecDeque::new(),
            my_count: 0,
            my_last: None,
        }
    }

    pub fn tail(&self) -> Slot {
        self.tail
    }

    pub fn last_used(&self) -> Option<Slot> {
        self.tail.previous()
    }

    pub fn my_count(&self) -> u32 {
        self.my_count
    }

    pub fn my_last(&self) -> Option<Outcome> {
        self.my_last
    }

    pub fn entry(&self, request: Request) -> Entry {
        Entry {
            thread: self.me,
            request,
        }
    }

    pub fn apply(&mut self, entry: Entry) -> Outcome {
        let outcome = match entry.request {
            Request::Put(value) => {
                self.queue.push_back(value);
                Outcome::Put
            }
            Request::Take => self
                .queue
                .pop_front()
                .map_or(Outcome::FoundEmpty, Outcome::Took),
        };
        self.tail = self.tail.next();
        if entry.thread == self.me {
            self.my_count = self.my_count.saturating_add(1);
            self.my_last = Some(outcome);
        }
        outcome
    }
}
