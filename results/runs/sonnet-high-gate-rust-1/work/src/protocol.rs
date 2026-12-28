use std::fmt;

use crate::state::ThreadId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Thread(ThreadId),
    LockRead,
    LockWrite,
    Unlock,
    Number(u32),
    Stale,
    Woke,
    Cancel,
}

impl Input {
    pub fn parse(line: &str) -> Option<Self> {
        match line {
            "lock_read" => Some(Self::LockRead),
            "lock_write" => Some(Self::LockWrite),
            "unlock" => Some(Self::Unlock),
            "stale" => Some(Self::Stale),
            "woke" => Some(Self::Woke),
            "cancel" => Some(Self::Cancel),
            other => match other.strip_prefix("thread ") {
                Some(number) => ThreadId::from_number(number.parse().ok()?).map(Self::Thread),
                None => other.parse().ok().map(Self::Number),
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    Load,
    Cas { old: u32, new: u32 },
    Add(u32),
    Wait(u32),
    WakeAll,
    Done,
    GaveUp,
}

impl fmt::Display for Output {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Load => f.write_str("load 0"),
            Self::Cas { old, new } => write!(f, "cas 0 {old} {new}"),
            Self::Add(delta) => write!(f, "add 0 {delta}"),
            Self::Wait(value) => write!(f, "wait 0 {value}"),
            Self::WakeAll => write!(f, "wake 0 {}", crate::state::THREADS),
            Self::Done => f.write_str("done"),
            Self::GaveUp => f.write_str("gave_up"),
        }
    }
}
