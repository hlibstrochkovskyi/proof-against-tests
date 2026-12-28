pub mod explore;
pub mod faulty;

use std::fmt::Debug;
use std::hash::Hash;

pub trait Program: Clone + Debug + Hash + Send {
    fn answer(&mut self, line: &str) -> String;
}

impl Program for solution::Machine {
    fn answer(&mut self, line: &str) -> String {
        Self::answer(self, line)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    Read,
    Write,
}

impl Mode {
    pub fn conflicts(self, other: Self) -> bool {
        self == Self::Write || other == Self::Write
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Request {
    Lock(Mode),
    Unlock(Mode),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Op {
    Load(usize),
    Store(usize, u32),
    Cas(usize, u32, u32),
    Add(usize, u32),
    Wait(usize, u32),
    Wake(usize, u32),
}

enum Output {
    Op(Op),
    Done,
    GaveUp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Patience {
    Kept,
    Lost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stage {
    Between(Option<Mode>),
    Busy {
        request: Request,
        op: Op,
        patience: Patience,
    },
    Asleep {
        mode: Mode,
        word: usize,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Broken {
    Exclusion,
    SleepsForNothing,
    Overtaken,
    ReaderWaits,
    BusyWaiting,
    NoisyWhenFree,
    Protocol,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checks {
    All,
    Only(Broken),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Budget {
    Endless,
    Locks(u8),
}

#[derive(Clone, Copy, Debug)]
pub enum Move {
    Start(usize, Mode),
    Unlock(usize),
    Run { thread: usize, pick: usize },
    WakeForNoReason(usize),
    Cancel(usize),
}

#[derive(Clone, Debug, Hash)]
struct Thread<P> {
    program: P,
    stage: Stage,
    ahead: u8,
    budget: Budget,
}

#[derive(Clone, Debug, Hash)]
pub struct World<P, const N: usize> {
    words: [u32; 8],
    threads: [Thread<P>; N],
}

struct Solo {
    end: Stage,
    signalled: bool,
}

const STEP_LIMIT: usize = 60;

fn parse(line: &str) -> Option<Output> {
    let tokens: Vec<&str> = line.split(' ').collect();
    let word = |token: &str| token.parse::<usize>().ok().filter(|&w| w < 8);
    let value = |token: &str| token.parse::<u32>().ok();
    Some(match tokens[..] {
        ["done"] => Output::Done,
        ["gave_up"] => Output::GaveUp,
        ["load", w] => Output::Op(Op::Load(word(w)?)),
        ["store", w, v] => Output::Op(Op::Store(word(w)?, value(v)?)),
        ["cas", w, old, new] => Output::Op(Op::Cas(word(w)?, value(old)?, value(new)?)),
        ["add", w, d] => Output::Op(Op::Add(word(w)?, value(d)?)),
        ["wait", w, v] => Output::Op(Op::Wait(word(w)?, value(v)?)),
        ["wake", w, n] => Output::Op(Op::Wake(word(w)?, value(n)?)),
        _ => return None,
    })
}

impl<P: Program, const N: usize> World<P, N> {
    pub fn new(program: &P, budget: Budget) -> Self {
        Self {
            words: [0; 8],
            threads: std::array::from_fn(|k| {
                let mut program = program.clone();
                assert_eq!(program.answer(&format!("thread {}", k + 1)), "done");
                Thread {
                    program,
                    stage: Stage::Between(None),
                    ahead: 0,
                    budget,
                }
            }),
        }
    }

    pub fn stage(&self, thread: usize) -> Stage {
        self.threads[thread].stage
    }

    fn stages(&self) -> impl Iterator<Item = Stage> {
        self.threads.iter().map(|thread| thread.stage)
    }

    fn nobody_waits_behind(&mut self, thread: usize) {
        for other in &mut self.threads {
            other.ahead &= !(1 << thread);
        }
    }

    fn feed(
        &mut self,
        me: usize,
        request: Request,
        patience: Patience,
        line: &str,
    ) -> Result<(), Broken> {
        let printed = self.threads[me].program.answer(line);
        let stage = match (parse(&printed).ok_or(Broken::Protocol)?, request) {
            (Output::Op(Op::Wait(..)), Request::Unlock(_)) => return Err(Broken::Protocol),
            (Output::Op(Op::Wait(..)), _) if patience == Patience::Lost => {
                return Err(Broken::Protocol);
            }
            (Output::Op(op), _) => Stage::Busy {
                request,
                op,
                patience,
            },
            (Output::Done, Request::Unlock(_)) => Stage::Between(None),
            (Output::Done, Request::Lock(mode)) => {
                let clash =
                    |stage| matches!(stage, Stage::Between(Some(held)) if mode.conflicts(held));
                if self.stages().any(clash) {
                    return Err(Broken::Exclusion);
                }
                if self.threads[me].ahead != 0 {
                    return Err(Broken::Overtaken);
                }
                self.nobody_waits_behind(me);
                Stage::Between(Some(mode))
            }
            (Output::GaveUp, Request::Lock(_)) if patience == Patience::Lost => {
                self.threads[me].ahead = 0;
                Stage::Between(None)
            }
            (Output::GaveUp, _) => return Err(Broken::Protocol),
        };
        self.threads[me].stage = stage;
        Ok(())
    }

    fn run(&mut self, me: usize, pick: usize) -> Result<(), Broken> {
        let Stage::Busy {
            request,
            op,
            patience,
        } = self.stage(me)
        else {
            return Ok(());
        };
        let reply = match op {
            Op::Load(w) => self.words[w].to_string(),
            Op::Store(w, v) => {
                self.words[w] = v;
                "ok".to_owned()
            }
            Op::Cas(w, old, new) => {
                let seen = self.words[w];
                if seen == old {
                    self.words[w] = new;
                }
                seen.to_string()
            }
            Op::Add(w, d) => {
                let seen = self.words[w];
                self.words[w] = seen.wrapping_add(d);
                seen.to_string()
            }
            Op::Wait(w, v) if self.words[w] == v => {
                let Request::Lock(mode) = request else {
                    return Err(Broken::Protocol);
                };
                self.threads[me].stage = Stage::Asleep { mode, word: w };
                return Ok(());
            }
            Op::Wait(..) => "stale".to_owned(),
            Op::Wake(w, n) => {
                let mut sleepers: Vec<usize> = (0..N)
                    .filter(|&k| matches!(self.stage(k), Stage::Asleep { word, .. } if word == w))
                    .collect();
                let count = sleepers.len().min(usize::try_from(n).unwrap());
                if !sleepers.is_empty() {
                    let turn = pick % sleepers.len();
                    sleepers.rotate_left(turn);
                }
                for &sleeper in &sleepers[..count] {
                    self.rouse(sleeper, Patience::Kept)?;
                }
                count.to_string()
            }
        };
        self.feed(me, request, patience, &reply)
    }

    fn rouse(&mut self, sleeper: usize, patience: Patience) -> Result<(), Broken> {
        let Stage::Asleep { mode, .. } = self.stage(sleeper) else {
            return Ok(());
        };
        let line = match patience {
            Patience::Kept => "woke",
            Patience::Lost => {
                self.nobody_waits_behind(sleeper);
                "cancel"
            }
        };
        self.feed(sleeper, Request::Lock(mode), patience, line)
    }

    pub fn apply(&mut self, step: Move) -> Result<(), Broken> {
        match step {
            Move::Start(me, mode) => {
                if self.stage(me) != Stage::Between(None) {
                    return Ok(());
                }
                self.threads[me].budget = match self.threads[me].budget {
                    Budget::Endless => Budget::Endless,
                    Budget::Locks(0) => return Ok(()),
                    Budget::Locks(left) => Budget::Locks(left - 1),
                };
                self.threads[me].ahead = (0..N)
                    .filter(|&k| {
                        matches!(self.stage(k), Stage::Asleep { mode: other, .. } if mode.conflicts(other))
                    })
                    .fold(0, |mask, k| mask | 1 << k);
                let line = match mode {
                    Mode::Read => "lock_read",
                    Mode::Write => "lock_write",
                };
                self.feed(me, Request::Lock(mode), Patience::Kept, line)
            }
            Move::Unlock(me) => {
                let Stage::Between(Some(mode)) = self.stage(me) else {
                    return Ok(());
                };
                self.threads[me].stage = Stage::Between(None);
                self.feed(me, Request::Unlock(mode), Patience::Kept, "unlock")
            }
            Move::Run { thread, pick } => self.run(thread, pick),
            Move::WakeForNoReason(thread) => self.rouse(thread, Patience::Kept),
            Move::Cancel(thread) => self.rouse(thread, Patience::Lost),
        }
    }

    pub fn moves(&self) -> Vec<Move> {
        let mut moves = Vec::new();
        for thread in 0..N {
            match self.stage(thread) {
                Stage::Between(None) if self.threads[thread].budget == Budget::Locks(0) => {}
                Stage::Between(None) => {
                    moves.push(Move::Start(thread, Mode::Read));
                    moves.push(Move::Start(thread, Mode::Write));
                }
                Stage::Between(Some(_)) => moves.push(Move::Unlock(thread)),
                Stage::Busy {
                    op: Op::Wake(w, _), ..
                } => {
                    let sleepers = self
                        .stages()
                        .filter(|stage| matches!(stage, Stage::Asleep { word, .. } if *word == w))
                        .count();
                    moves.extend((0..sleepers.max(1)).map(|pick| Move::Run { thread, pick }));
                }
                Stage::Busy { .. } => moves.push(Move::Run { thread, pick: 0 }),
                Stage::Asleep { .. } => {
                    moves.push(Move::WakeForNoReason(thread));
                    moves.push(Move::Cancel(thread));
                }
            }
        }
        moves
    }

    fn solo(&self, me: usize) -> Result<Solo, Broken> {
        let mut world = self.clone();
        let mut signalled = false;
        for _ in 0..=STEP_LIMIT {
            match world.stage(me) {
                Stage::Busy { op, .. } => {
                    signalled |= matches!(op, Op::Wait(..) | Op::Wake(..));
                    world.run(me, 0)?;
                }
                end @ (Stage::Between(_) | Stage::Asleep { .. }) => {
                    return Ok(Solo { end, signalled });
                }
            }
        }
        Err(Broken::BusyWaiting)
    }

    fn sleepers_have_a_reason(&self) -> bool {
        if self.stages().any(|s| matches!(s, Stage::Busy { .. })) {
            return true;
        }
        let mut sleepers = self
            .stages()
            .filter_map(|stage| match stage {
                Stage::Asleep { mode, .. } => Some(mode),
                Stage::Between(_) | Stage::Busy { .. } => None,
            })
            .peekable();
        sleepers.peek().is_none()
            || sleepers.any(|mode| {
                self.stages()
                    .any(|s| matches!(s, Stage::Between(Some(held)) if held.conflicts(mode)))
            })
    }

    fn writer_around(&self) -> bool {
        self.stages().any(|stage| match stage {
            Stage::Between(held) => held == Some(Mode::Write),
            Stage::Busy {
                request: Request::Lock(mode) | Request::Unlock(mode),
                ..
            }
            | Stage::Asleep { mode, .. } => mode == Mode::Write,
        })
    }

    fn quiet_when_free(&self) -> Result<(), Broken> {
        for me in 0..N {
            let others_away =
                (0..N).all(|k| k == me || matches!(self.stage(k), Stage::Between(None)));
            let steps = match self.stage(me) {
                Stage::Between(None) => {
                    vec![Move::Start(me, Mode::Read), Move::Start(me, Mode::Write)]
                }
                Stage::Between(Some(_)) => vec![Move::Unlock(me)],
                Stage::Busy { .. } | Stage::Asleep { .. } => Vec::new(),
            };
            for step in steps.into_iter().filter(|_| others_away) {
                let mut world = self.clone();
                world.apply(step)?;
                if world.solo(me)?.signalled {
                    return Err(Broken::NoisyWhenFree);
                }
            }
        }
        Ok(())
    }

    fn readers_share(&self) -> Result<(), Broken> {
        if self.writer_around() {
            return Ok(());
        }
        for me in 0..N {
            let end = match self.stage(me) {
                Stage::Busy { .. } => self.solo(me)?.end,
                resting @ (Stage::Between(_) | Stage::Asleep { .. }) => resting,
            };
            if matches!(end, Stage::Asleep { .. }) {
                return Err(Broken::ReaderWaits);
            }
        }
        Ok(())
    }

    fn nobody_spins(&self) -> Result<(), Broken> {
        (0..N).try_for_each(|me| self.solo(me).map(|_| ()))
    }

    pub fn inspect(&self, checks: Checks) -> Result<(), Broken> {
        let wanted = |broken| checks == Checks::All || checks == Checks::Only(broken);
        if wanted(Broken::SleepsForNothing) && !self.sleepers_have_a_reason() {
            return Err(Broken::SleepsForNothing);
        }
        if wanted(Broken::BusyWaiting) {
            self.nobody_spins()?;
        }
        if wanted(Broken::ReaderWaits) {
            self.readers_share()?;
        }
        if wanted(Broken::NoisyWhenFree) {
            self.quiet_when_free()?;
        }
        Ok(())
    }
}
