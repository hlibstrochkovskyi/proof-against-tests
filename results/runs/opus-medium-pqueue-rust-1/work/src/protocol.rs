use std::fmt;

use crate::log::{Entry, Outcome, Request, Slot, ThreadId, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Start(ThreadId),
    Request(Request),
    Saved,
    Word(u32),
}

impl Input {
    pub fn parse(line: &str) -> Option<Self> {
        let mut tokens = line.split_ascii_whitespace();
        match tokens.next()? {
            "start" => ThreadId::parse(tokens.next()?).map(Self::Start),
            "put" => {
                let value = Value::new(tokens.next()?.parse().ok()?)?;
                Some(Self::Request(Request::Put(value)))
            }
            "take" => Some(Self::Request(Request::Take)),
            "ok" => Some(Self::Saved),
            word => word.parse().ok().map(Self::Word),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    Load(Slot),
    Append(Slot, Entry),
    Save(Slot),
    Ready { count: u32, last: Option<Outcome> },
    Done(Outcome),
    Refused,
}

impl fmt::Display for Output {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Load(slot) => write!(f, "load {slot}"),
            Self::Append(slot, entry) => write!(f, "cas {slot} 0 {}", entry.encode()),
            Self::Save(slot) => write!(f, "save {slot}"),
            Self::Ready { count, last } => {
                write!(f, "ready {count} {}", last.map_or(0, Outcome::code))
            }
            Self::Done(Outcome::Put) => write!(f, "done"),
            Self::Done(outcome @ (Outcome::Took(_) | Outcome::FoundEmpty)) => {
                write!(f, "done {}", outcome.code())
            }
            Self::Refused => write!(f, "refused"),
        }
    }
}
