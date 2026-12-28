use crate::queue::Mode;
use crate::thread::ThreadId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Thread(ThreadId),
    Lock(Mode),
    Unlock,
    Stored,
    Value(u32),
    Stale,
    Woke,
    Cancel,
}

impl Input {
    pub fn parse(line: &str) -> Option<Self> {
        match line {
            "lock_read" => Some(Self::Lock(Mode::Read)),
            "lock_write" => Some(Self::Lock(Mode::Write)),
            "unlock" => Some(Self::Unlock),
            "ok" => Some(Self::Stored),
            "stale" => Some(Self::Stale),
            "woke" => Some(Self::Woke),
            "cancel" => Some(Self::Cancel),
            _ => match line.strip_prefix("thread ") {
                Some(number) => ThreadId::from_number(number.parse().ok()?).map(Self::Thread),
                None => line.parse().ok().map(Self::Value),
            },
        }
    }
}
