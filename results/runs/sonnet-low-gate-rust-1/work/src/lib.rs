pub mod state;

use std::marker::PhantomData;

use state::{Id, Mode, State, Waiter};

const WORD: u32 = 0;
const EVERYONE: u32 = 6;

pub trait Policy {
    fn arrive(state: &mut State, waiter: Waiter) {
        state.queue.push(waiter);
        state.admit();
    }

    fn leave(state: &mut State, id: Id) {
        state.queue.remove(id);
        state.admit();
    }

    fn release(state: &mut State, id: Id) {
        state.holders = state.holders.without(id);
        state.admit();
    }

    fn must_wake(before: &State, after: &State) -> bool {
        after.granted_since(before)
    }

    fn park() -> Park {
        Park::Sleep
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Park {
    Sleep,
    Poll,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Fair;

impl Policy for Fair {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Command {
    Ready,
    Load,
    Cas { old: u32, new: u32 },
    Wait(u32),
    WakeAll,
    Done,
    GaveUp,
}

impl Command {
    fn line(self) -> String {
        match self {
            Command::Ready | Command::Done => "done".to_owned(),
            Command::Load => format!("load {WORD}"),
            Command::Cas { old, new } => format!("cas {WORD} {old} {new}"),
            Command::Wait(value) => format!("wait {WORD} {value}"),
            Command::WakeAll => format!("wake {WORD} {EVERYONE}"),
            Command::GaveUp => "gave_up".to_owned(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Goal {
    Enter(Mode),
    Check,
    Withdraw,
    Release,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Ending {
    Done,
    GaveUp,
}

impl Ending {
    fn command(self) -> Command {
        match self {
            Ending::Done => Command::Done,
            Ending::GaveUp => Command::GaveUp,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Phase {
    Unnamed,
    Idle(Id),
    Loading(Id, Goal),
    Swapping(Id, Goal, u32),
    Parked(Id),
    Waking(Id, Ending),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Machine<P: Policy = Fair> {
    phase: Phase,
    policy: PhantomData<P>,
}

impl<P: Policy> Default for Machine<P> {
    fn default() -> Self {
        Self {
            phase: Phase::Unnamed,
            policy: PhantomData,
        }
    }
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }
}

impl<P: Policy> Machine<P> {
    pub fn answer(&mut self, line: &str) -> String {
        let (phase, command) = Self::step(self.phase, line);
        self.phase = phase;
        command.line()
    }

    fn step(phase: Phase, line: &str) -> (Phase, Command) {
        let ignored = (phase, Command::Ready);
        match phase {
            Phase::Unnamed => line
                .strip_prefix("thread ")
                .and_then(|n| n.parse().ok())
                .and_then(Id::from_code)
                .map_or(ignored, |me| (Phase::Idle(me), Command::Ready)),
            Phase::Idle(me) => {
                let goal = match line {
                    "lock_read" => Goal::Enter(Mode::Read),
                    "lock_write" => Goal::Enter(Mode::Write),
                    "unlock" => Goal::Release,
                    _ => return ignored,
                };
                (Phase::Loading(me, goal), Command::Load)
            }
            Phase::Loading(me, goal) => line
                .parse()
                .map_or(ignored, |word| Self::decide(me, goal, word)),
            Phase::Swapping(me, goal, old) => line.parse().map_or(ignored, |seen: u32| {
                if seen == old {
                    Self::swapped(me, goal, old)
                } else {
                    Self::decide(me, goal, seen)
                }
            }),
            Phase::Parked(me) => match line {
                "stale" | "woke" => (Phase::Loading(me, Goal::Check), Command::Load),
                "cancel" => (Phase::Loading(me, Goal::Withdraw), Command::Load),
                _ => ignored,
            },
            Phase::Waking(me, ending) => (Phase::Idle(me), ending.command()),
        }
    }

    fn change(me: Id, goal: Goal, before: State) -> State {
        let mut after = before;
        match goal {
            Goal::Enter(mode) => P::arrive(&mut after, Waiter { id: me, mode }),
            Goal::Withdraw => P::leave(&mut after, me),
            Goal::Release => P::release(&mut after, me),
            Goal::Check => {}
        }
        after
    }

    fn decide(me: Id, goal: Goal, word: u32) -> (Phase, Command) {
        let before = State::decode(word);
        match goal {
            Goal::Check | Goal::Withdraw if before.holders.contains(me) => {
                (Phase::Idle(me), Command::Done)
            }
            Goal::Check => Self::park(me, word),
            Goal::Enter(_) | Goal::Withdraw | Goal::Release => {
                let new = Self::change(me, goal, before).encode();
                (
                    Phase::Swapping(me, goal, word),
                    Command::Cas { old: word, new },
                )
            }
        }
    }

    fn swapped(me: Id, goal: Goal, old: u32) -> (Phase, Command) {
        let before = State::decode(old);
        let after = Self::change(me, goal, before);
        let ending = match goal {
            Goal::Enter(_) if !after.holders.contains(me) => {
                return Self::park(me, after.encode());
            }
            Goal::Withdraw => Ending::GaveUp,
            Goal::Enter(_) | Goal::Check | Goal::Release => Ending::Done,
        };
        let others_granted = !matches!(goal, Goal::Enter(_)) && P::must_wake(&before, &after);
        if others_granted {
            (Phase::Waking(me, ending), Command::WakeAll)
        } else {
            (Phase::Idle(me), ending.command())
        }
    }

    fn park(me: Id, word: u32) -> (Phase, Command) {
        match P::park() {
            Park::Sleep => (Phase::Parked(me), Command::Wait(word)),
            Park::Poll => (Phase::Loading(me, Goal::Check), Command::Load),
        }
    }
}
