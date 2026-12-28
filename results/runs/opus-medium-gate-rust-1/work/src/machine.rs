use crate::command::{Command, Signal};
use crate::input::Input;
use crate::queue::{Entry, Mode, Queue};
use crate::thread::{ThreadId, ThreadSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Exit {
    Unlocked,
    GaveUp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Phase {
    Free,
    Holding(Mode),
    Joining {
        mode: Mode,
        seen: Queue,
    },
    Lowering(Mode),
    Checking(Mode),
    Sleeping {
        mode: Mode,
        seen: Queue,
    },
    Unlocking {
        seen: Queue,
    },
    Cancelling {
        mode: Mode,
        seen: Queue,
    },
    Raising {
        exit: Exit,
        target: ThreadId,
        rest: ThreadSet,
    },
    Waking {
        exit: Exit,
        rest: ThreadSet,
    },
}

type Step = (Phase, Command);

fn join(me: ThreadId, mode: Mode, seen: Queue) -> Step {
    let new = seen.joined_by(Entry { thread: me, mode });
    (
        Phase::Joining { mode, seen },
        Command::SwapQueue { old: seen, new },
    )
}

fn unlock(me: ThreadId, seen: Queue) -> Step {
    let new = seen.left_by(me);
    (
        Phase::Unlocking { seen },
        Command::SwapQueue { old: seen, new },
    )
}

fn cancel(me: ThreadId, mode: Mode, seen: Queue) -> Step {
    let new = seen.left_by(me);
    (
        Phase::Cancelling { mode, seen },
        Command::SwapQueue { old: seen, new },
    )
}

const fn acquired(mode: Mode) -> Step {
    (Phase::Holding(mode), Command::Done)
}

const fn lower(me: ThreadId, mode: Mode) -> Step {
    (
        Phase::Lowering(mode),
        Command::SetSignal(me, Signal::Lowered),
    )
}

fn wake_all(exit: Exit, sleepers: ThreadSet) -> Step {
    match (sleepers.split_first(), exit) {
        (Some((target, rest)), _) => (
            Phase::Raising { exit, target, rest },
            Command::SetSignal(target, Signal::Raised),
        ),
        (None, Exit::Unlocked) => (Phase::Free, Command::Done),
        (None, Exit::GaveUp) => (Phase::Free, Command::GaveUp),
    }
}

fn leave(me: ThreadId, exit: Exit, seen: Queue) -> Step {
    wake_all(exit, seen.left_by(me).owners().without(seen.owners()))
}

fn advance(me: ThreadId, phase: Phase, input: Input) -> Option<Step> {
    match (phase, input) {
        (Phase::Free, Input::Lock(mode)) => Some(join(me, mode, Queue::default())),
        (Phase::Holding(mode), Input::Unlock) => {
            let alone = Queue::default().joined_by(Entry { thread: me, mode });
            Some(unlock(me, alone))
        }
        (Phase::Joining { mode, seen }, Input::Value(word)) => {
            let found = Queue::from_word(word);
            Some(if found != seen {
                join(me, mode, found)
            } else if seen
                .joined_by(Entry { thread: me, mode })
                .owners()
                .contains(me)
            {
                acquired(mode)
            } else {
                lower(me, mode)
            })
        }
        (Phase::Lowering(mode), Input::Stored) => Some((Phase::Checking(mode), Command::LoadQueue)),
        (Phase::Checking(mode), Input::Value(word)) => {
            let seen = Queue::from_word(word);
            Some(if seen.owners().contains(me) {
                acquired(mode)
            } else {
                (
                    Phase::Sleeping { mode, seen },
                    Command::SleepWhileLowered(me),
                )
            })
        }
        (Phase::Sleeping { mode, .. }, Input::Stale | Input::Woke) => Some(lower(me, mode)),
        (Phase::Sleeping { mode, seen }, Input::Cancel) => Some(cancel(me, mode, seen)),
        (Phase::Unlocking { seen }, Input::Value(word)) => {
            let found = Queue::from_word(word);
            Some(if found == seen {
                leave(me, Exit::Unlocked, seen)
            } else {
                unlock(me, found)
            })
        }
        (Phase::Cancelling { mode, seen }, Input::Value(word)) => {
            let found = Queue::from_word(word);
            Some(if found == seen {
                leave(me, Exit::GaveUp, seen)
            } else if found.owners().contains(me) {
                acquired(mode)
            } else {
                cancel(me, mode, found)
            })
        }
        (Phase::Raising { exit, target, rest }, Input::Stored) => {
            Some((Phase::Waking { exit, rest }, Command::Wake(target)))
        }
        (Phase::Waking { exit, rest }, Input::Value(_)) => Some(wake_all(exit, rest)),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum State {
    #[default]
    Unnamed,
    Named(ThreadId, Phase),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Machine {
    state: State,
}

const MALFORMED: &str = "-";

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        let step = Input::parse(line).and_then(|input| match (self.state, input) {
            (State::Unnamed, Input::Thread(me)) => {
                Some((State::Named(me, Phase::Free), Command::Done))
            }
            (State::Unnamed, _) => None,
            (State::Named(me, phase), input) => {
                advance(me, phase, input).map(|(phase, command)| (State::Named(me, phase), command))
            }
        });
        match step {
            Some((state, command)) => {
                self.state = state;
                command.to_string()
            }
            None => MALFORMED.to_owned(),
        }
    }
}
