use std::fmt;

use crate::queue::Queue;
use crate::thread::ThreadId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Lowered,
    Raised,
}

impl Signal {
    const fn word(self) -> u32 {
        match self {
            Self::Lowered => 0,
            Self::Raised => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    LoadQueue,
    SwapQueue { old: Queue, new: Queue },
    SetSignal(ThreadId, Signal),
    SleepWhileLowered(ThreadId),
    Wake(ThreadId),
    Done,
    GaveUp,
}

const QUEUE_WORD: u32 = 0;

impl fmt::Display for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LoadQueue => write!(f, "load {QUEUE_WORD}"),
            Self::SwapQueue { old, new } => {
                write!(f, "cas {QUEUE_WORD} {} {}", old.word(), new.word())
            }
            Self::SetSignal(owner, signal) => {
                write!(f, "store {} {}", owner.number(), signal.word())
            }
            Self::SleepWhileLowered(owner) => {
                write!(f, "wait {} {}", owner.number(), Signal::Lowered.word())
            }
            Self::Wake(owner) => write!(f, "wake {} 1", owner.number()),
            Self::Done => f.write_str("done"),
            Self::GaveUp => f.write_str("gave_up"),
        }
    }
}
