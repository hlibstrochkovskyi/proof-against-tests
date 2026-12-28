mod protocol;
pub mod state;

use protocol::{Input, Output};
use state::{Holders, Lock, Mode, ThreadId, Waiter, release_delta};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Aim {
    Join,
    Watch,
    Leave,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Then {
    Watch(u32),
    Done,
    GaveUp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Locking {
    Reading(Aim),
    Swapping { aim: Aim, from: u32 },
    Waking(Then),
    Sleeping,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Unlocking {
    Releasing(Mode),
    Swapping { from: u32 },
    Waking,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Phase {
    #[default]
    Unnamed,
    Idle(ThreadId),
    Holding(ThreadId, Mode),
    Locking(Waiter, Locking),
    Unlocking(ThreadId, Unlocking),
}

type Step = (Phase, Output);

fn holding(me: Waiter) -> Step {
    (Phase::Holding(me.thread, me.mode), Output::Done)
}

fn planned(me: Waiter, aim: Aim, before: Lock) -> Lock {
    match aim {
        Aim::Join => before.joined(me),
        Aim::Watch => before.promoted(),
        Aim::Leave => before.left(me.thread),
    }
}

fn look(me: Waiter, aim: Aim, word: u32) -> Step {
    let before = Lock::decode(word);
    let granted = match aim {
        Aim::Join => false,
        Aim::Watch | Aim::Leave => !before.queue.contains(me.thread),
    };
    if granted {
        return holding(me);
    }
    let after = planned(me, aim, before);
    if after == before {
        (Phase::Locking(me, Locking::Sleeping), Output::Wait(word))
    } else {
        (
            Phase::Locking(me, Locking::Swapping { aim, from: word }),
            Output::Cas {
                old: word,
                new: after.encode(),
            },
        )
    }
}

fn follow(me: Waiter, then: Then) -> Step {
    match then {
        Then::Watch(word) => look(me, Aim::Watch, word),
        Then::Done => holding(me),
        Then::GaveUp => (Phase::Idle(me.thread), Output::GaveUp),
    }
}

fn swapped(me: Waiter, aim: Aim, from: u32) -> Step {
    let before = Lock::decode(from);
    let after = planned(me, aim, before);
    let then = match aim {
        Aim::Leave => Then::GaveUp,
        Aim::Join | Aim::Watch if after.queue.contains(me.thread) => Then::Watch(after.encode()),
        Aim::Join | Aim::Watch => Then::Done,
    };
    if after.promoted_others(before, me.thread) {
        (Phase::Locking(me, Locking::Waking(then)), Output::WakeAll)
    } else {
        follow(me, then)
    }
}

fn settle(me: ThreadId, word: u32) -> Step {
    let before = Lock::decode(word);
    let after = before.promoted();
    if after == before {
        (Phase::Idle(me), Output::Done)
    } else {
        (
            Phase::Unlocking(me, Unlocking::Swapping { from: word }),
            Output::Cas {
                old: word,
                new: after.encode(),
            },
        )
    }
}

fn readers_may_sleep(word: u32) -> bool {
    let lock = Lock::decode(word);
    lock == lock.promoted() && matches!(lock.holders, Holders::Readers(_))
}

fn lock(thread: ThreadId, mode: Mode) -> Step {
    let me = Waiter { thread, mode };
    (
        Phase::Locking(me, Locking::Reading(Aim::Join)),
        Output::Load,
    )
}

fn step(phase: Phase, input: Input) -> Step {
    match (phase, input) {
        (Phase::Unnamed, Input::Thread(me)) => (Phase::Idle(me), Output::Done),
        (Phase::Idle(me), Input::LockRead) => lock(me, Mode::Read),
        (Phase::Idle(me), Input::LockWrite) => lock(me, Mode::Write),
        (Phase::Holding(me, mode), Input::Unlock) => (
            Phase::Unlocking(me, Unlocking::Releasing(mode)),
            Output::Add(release_delta(me, mode)),
        ),
        (Phase::Locking(me, Locking::Reading(aim)), Input::Number(word)) => look(me, aim, word),
        (Phase::Locking(me, Locking::Swapping { aim, from }), Input::Number(seen)) => {
            if seen == from {
                swapped(me, aim, from)
            } else {
                look(me, aim, seen)
            }
        }
        (Phase::Locking(me, Locking::Waking(then)), Input::Number(_)) => follow(me, then),
        (Phase::Locking(me, Locking::Sleeping), Input::Stale | Input::Woke) => (
            Phase::Locking(me, Locking::Reading(Aim::Watch)),
            Output::Load,
        ),
        (Phase::Locking(me, Locking::Sleeping), Input::Cancel) => (
            Phase::Locking(me, Locking::Reading(Aim::Leave)),
            Output::Load,
        ),
        (Phase::Unlocking(me, Unlocking::Releasing(mode)), Input::Number(seen)) => {
            settle(me, seen.wrapping_add(release_delta(me, mode)))
        }
        (Phase::Unlocking(me, Unlocking::Swapping { from }), Input::Number(seen)) => {
            if seen == from || readers_may_sleep(seen) {
                (Phase::Unlocking(me, Unlocking::Waking), Output::WakeAll)
            } else {
                settle(me, seen)
            }
        }
        (Phase::Unlocking(me, Unlocking::Waking), Input::Number(_)) => {
            (Phase::Idle(me), Output::Done)
        }
        (unchanged, _) => (unchanged, Output::Done),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Machine {
    phase: Phase,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        let output = match Input::parse(line) {
            Some(input) => {
                let (phase, output) = step(self.phase, input);
                self.phase = phase;
                output
            }
            None => Output::Done,
        };
        output.to_string()
    }
}
