use std::hash::Hash;

use solution::Machine;
use solution::state::Mode;

pub const PATIENCE: usize = 60;
pub const ENDLESS: u8 = 3;

pub trait Program: Clone + Eq + Hash {
    fn answer(&mut self, line: &str) -> String;
}

impl Program for Machine {
    fn answer(&mut self, line: &str) -> String {
        Machine::answer(self, line)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    R1,
    R2,
    R3,
    R4,
    R5,
    R6,
    Protocol,
}

pub const ALL_RULES: &[Rule] = &[Rule::R1, Rule::R2, Rule::R3, Rule::R4, Rule::R5, Rule::R6];

#[derive(Debug)]
pub struct Broken {
    pub rule: Rule,
    pub what: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Call {
    Lock(Mode),
    Unlock { mode: Mode, released: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MemOp {
    Load,
    Store(u32),
    Cas(u32, u32),
    Add(u32),
    Wait(u32),
    Wake(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Status {
    Between(Option<Mode>),
    Running {
        call: Call,
        op: MemOp,
        cancelled: bool,
    },
    Asleep {
        call: Call,
    },
}

#[derive(Clone, Copy, Debug)]
pub enum Action {
    Call(usize, Mode),
    Step(usize, u32),
    Spurious(usize),
    Cancel(usize),
}

#[derive(Clone)]
pub struct Thread<P> {
    pub program: P,
    pub status: Status,
    pub must_follow: u8,
    pub alone: bool,
    pub requests: u8,
}

#[derive(Clone)]
pub struct World<P> {
    pub memory: u32,
    pub threads: Vec<Thread<P>>,
    pub rules: &'static [Rule],
}

enum Line {
    Op(MemOp),
    Done,
    GaveUp,
}

fn parse(line: &str) -> Option<Line> {
    let tokens: Vec<&str> = line.split(' ').collect();
    let number = |token: &str| token.parse::<u32>().ok();
    let op = match tokens.as_slice() {
        ["done"] => return Some(Line::Done),
        ["gave_up"] => return Some(Line::GaveUp),
        ["load", "0"] => MemOp::Load,
        ["store", "0", v] => MemOp::Store(number(v)?),
        ["cas", "0", old, new] => MemOp::Cas(number(old)?, number(new)?),
        ["add", "0", d] => MemOp::Add(number(d)?),
        ["wait", "0", v] => MemOp::Wait(number(v)?),
        ["wake", "0", n] => MemOp::Wake(n.parse().ok()?),
        _ => return None,
    };
    Some(Line::Op(op))
}

fn broken(rule: Rule, what: impl Into<String>) -> Broken {
    Broken {
        rule,
        what: what.into(),
    }
}

impl<P: Program> World<P> {
    pub fn new(programs: Vec<P>, rules: &'static [Rule]) -> Self {
        let threads = programs
            .into_iter()
            .enumerate()
            .map(|(i, mut program)| {
                assert_eq!(program.answer(&format!("thread {}", i + 1)), "done");
                Thread {
                    program,
                    status: Status::Between(None),
                    must_follow: 0,
                    alone: false,
                    requests: ENDLESS,
                }
            })
            .collect();
        Self {
            memory: 0,
            threads,
            rules,
        }
    }

    #[must_use]
    pub fn limited(mut self, requests: u8) -> Self {
        assert!(requests < ENDLESS);
        for thread in &mut self.threads {
            thread.requests = requests;
        }
        self
    }

    fn check(&self, rule: Rule, holds: bool, what: &str) -> Result<(), Broken> {
        if holds || (rule != Rule::Protocol && !self.rules.contains(&rule)) {
            Ok(())
        } else {
            Err(broken(rule, what))
        }
    }

    fn sleepers(&self) -> Vec<usize> {
        (0..self.threads.len())
            .filter(|&i| matches!(self.threads[i].status, Status::Asleep { .. }))
            .collect()
    }

    fn wake_choices(&self, limit: usize) -> Vec<u32> {
        let sleepers = self.sleepers();
        let wanted = limit.min(sleepers.len());
        (0u32..1 << self.threads.len())
            .filter(|mask| {
                usize::try_from(mask.count_ones()).unwrap() == wanted
                    && (0..self.threads.len())
                        .all(|i| mask & (1 << i) == 0 || sleepers.contains(&i))
            })
            .collect()
    }

    pub fn actions(&self) -> Vec<Action> {
        let mut actions = Vec::new();
        for (i, thread) in self.threads.iter().enumerate() {
            match thread.status {
                Status::Between(None) if thread.requests == 0 => {}
                Status::Between(None) => {
                    actions.push(Action::Call(i, Mode::Read));
                    actions.push(Action::Call(i, Mode::Write));
                }
                Status::Between(Some(mode)) => actions.push(Action::Call(i, mode)),
                Status::Running {
                    op: MemOp::Wake(n), ..
                } => actions.extend(self.wake_choices(n).into_iter().map(|m| Action::Step(i, m))),
                Status::Running { .. } => actions.push(Action::Step(i, 0)),
                Status::Asleep { .. } => {
                    actions.push(Action::Spurious(i));
                    actions.push(Action::Cancel(i));
                }
            }
        }
        actions
    }

    pub fn apply(&mut self, action: Action) -> Result<(), Broken> {
        match action {
            Action::Call(i, mode) => self.call(i, mode)?,
            Action::Step(i, mask) => self.step(i, mask)?,
            Action::Spurious(i) => self.rouse(i, "woke", false)?,
            Action::Cancel(i) => {
                self.forget(i);
                self.rouse(i, "cancel", true)?;
            }
        }
        self.exclusion()?;
        self.justified_sleep()?;
        self.no_reader_sleeps_without_writers()?;
        self.clean_when_free()
    }

    fn call(&mut self, i: usize, mode: Mode) -> Result<(), Broken> {
        let Status::Between(held) = self.threads[i].status else {
            return Err(broken(Rule::Protocol, "request while busy"));
        };
        let others_free = (0..self.threads.len())
            .all(|j| j == i || self.threads[j].status == Status::Between(None));
        for thread in &mut self.threads {
            thread.alone = false;
        }
        self.threads[i].alone = others_free;
        let (call, line) = if let Some(mode) = held {
            let released = false;
            (Call::Unlock { mode, released }, "unlock")
        } else {
            let requests = &mut self.threads[i].requests;
            if *requests < ENDLESS {
                *requests = requests.saturating_sub(1);
            }
            self.threads[i].must_follow = self.conflicting_sleepers(mode);
            let line = match mode {
                Mode::Read => "lock_read",
                Mode::Write => "lock_write",
            };
            (Call::Lock(mode), line)
        };
        self.feed(i, line, call, false)
    }

    fn conflicting_sleepers(&self, mode: Mode) -> u8 {
        self.threads
            .iter()
            .enumerate()
            .filter(|(_, thread)| match thread.status {
                Status::Asleep {
                    call: Call::Lock(theirs),
                } => theirs.conflicts(mode),
                Status::Asleep {
                    call: Call::Unlock { .. },
                }
                | Status::Between(_)
                | Status::Running { .. } => false,
            })
            .fold(0, |set, (a, _)| set | (1 << a))
    }

    fn forget(&mut self, a: usize) {
        for thread in &mut self.threads {
            thread.must_follow &= !(1 << a);
        }
    }

    fn rouse(&mut self, i: usize, reply: &str, cancelled: bool) -> Result<(), Broken> {
        let Status::Asleep { call } = self.threads[i].status else {
            return Err(broken(Rule::Protocol, "woke a thread that was not asleep"));
        };
        self.feed(i, reply, call, cancelled)
    }

    fn feed(&mut self, i: usize, reply: &str, call: Call, cancelled: bool) -> Result<(), Broken> {
        let line = self.threads[i].program.answer(reply);
        match parse(&line) {
            None => Err(broken(Rule::Protocol, format!("bad line {line:?}"))),
            Some(Line::Op(op)) => {
                let quiet = !matches!(op, MemOp::Wait(_) | MemOp::Wake(_));
                self.check(
                    Rule::R6,
                    quiet || !self.threads[i].alone,
                    "wait or wake while alone",
                )?;
                self.check(
                    Rule::Protocol,
                    !(cancelled && matches!(op, MemOp::Wait(_))),
                    "wait after cancel",
                )?;
                self.threads[i].status = Status::Running {
                    call,
                    op,
                    cancelled,
                };
                Ok(())
            }
            Some(Line::Done) => match call {
                Call::Lock(mode) => {
                    self.check(
                        Rule::R3,
                        self.threads[i].must_follow == 0,
                        "overtook a sleeping thread",
                    )?;
                    self.forget(i);
                    self.threads[i].must_follow = 0;
                    self.threads[i].status = Status::Between(Some(mode));
                    Ok(())
                }
                Call::Unlock { .. } => {
                    self.threads[i].status = Status::Between(None);
                    Ok(())
                }
            },
            Some(Line::GaveUp) => {
                self.check(Rule::Protocol, cancelled, "gave_up without cancel")?;
                self.threads[i].must_follow = 0;
                self.threads[i].status = Status::Between(None);
                Ok(())
            }
        }
    }

    fn step(&mut self, i: usize, mask: u32) -> Result<(), Broken> {
        let Status::Running {
            mut call,
            op,
            cancelled,
        } = self.threads[i].status
        else {
            return Err(broken(Rule::Protocol, "no operation to run"));
        };
        if let Call::Unlock { released, .. } = &mut call {
            *released = true;
        }
        let reply = match op {
            MemOp::Load => self.memory.to_string(),
            MemOp::Store(value) => {
                self.memory = value;
                "ok".to_owned()
            }
            MemOp::Cas(old, new) => {
                let seen = self.memory;
                if seen == old {
                    self.memory = new;
                }
                seen.to_string()
            }
            MemOp::Add(delta) => {
                let seen = self.memory;
                self.memory = seen.wrapping_add(delta);
                seen.to_string()
            }
            MemOp::Wait(value) => {
                if self.memory == value {
                    self.threads[i].status = Status::Asleep { call };
                    return Ok(());
                }
                "stale".to_owned()
            }
            MemOp::Wake(limit) => {
                let chosen: Vec<usize> = self
                    .sleepers()
                    .into_iter()
                    .filter(|&s| mask & (1 << s) != 0)
                    .take(limit)
                    .collect();
                for &sleeper in &chosen {
                    self.rouse(sleeper, "woke", false)?;
                }
                chosen.len().to_string()
            }
        };
        self.feed(i, &reply, call, cancelled)
    }

    fn holders(&self) -> impl Iterator<Item = Mode> {
        self.threads.iter().filter_map(|t| match t.status {
            Status::Between(held) => held,
            Status::Running { .. } | Status::Asleep { .. } => None,
        })
    }

    fn exclusion(&self) -> Result<(), Broken> {
        let writers = self.holders().filter(|&m| m == Mode::Write).count();
        let all = self.holders().count();
        self.check(
            Rule::R1,
            writers == 0 || all == 1,
            "a writer shares the lock",
        )
    }

    fn justified_sleep(&self) -> Result<(), Broken> {
        let mut sleeping = Vec::new();
        for thread in &self.threads {
            match thread.status {
                Status::Running { .. } => return Ok(()),
                Status::Asleep {
                    call: Call::Lock(mode),
                } => sleeping.push(mode),
                Status::Asleep {
                    call: Call::Unlock { .. },
                } => return Err(broken(Rule::Protocol, "asleep in unlock")),
                Status::Between(_) => {}
            }
        }
        let justified = sleeping
            .iter()
            .any(|&s| self.holders().any(|h| h.conflicts(s)));
        self.check(
            Rule::R2,
            sleeping.is_empty() || justified,
            "everyone sleeps for no reason",
        )
    }

    fn no_reader_sleeps_without_writers(&self) -> Result<(), Broken> {
        let writer = self.threads.iter().any(|t| match t.status {
            Status::Between(held) => held == Some(Mode::Write),
            Status::Running { call, .. } | Status::Asleep { call } => matches!(
                call,
                Call::Lock(Mode::Write)
                    | Call::Unlock {
                        mode: Mode::Write,
                        ..
                    }
            ),
        });
        let reader_asleep = self.threads.iter().any(|t| {
            t.status
                == Status::Asleep {
                    call: Call::Lock(Mode::Read),
                }
        });
        self.check(
            Rule::R4,
            writer || !reader_asleep,
            "a reader sleeps although no writer is about",
        )
    }

    fn clean_when_free(&self) -> Result<(), Broken> {
        let free = self
            .threads
            .iter()
            .all(|t| t.status == Status::Between(None));
        self.check(
            Rule::R6,
            !free || self.memory == 0,
            "a free lock left traces",
        )
    }

    fn solo(&mut self, i: usize) -> Result<(), Broken> {
        for _ in 0..PATIENCE {
            let Status::Running { op, .. } = self.threads[i].status else {
                return Ok(());
            };
            let mask = match op {
                MemOp::Wake(n) => self.wake_choices(n).first().copied().unwrap_or(0),
                MemOp::Load | MemOp::Store(_) | MemOp::Cas(..) | MemOp::Add(_) | MemOp::Wait(_) => {
                    0
                }
            };
            self.apply(Action::Step(i, mask))?;
        }
        match self.threads[i].status {
            Status::Running { .. } => Err(broken(Rule::R5, "still running after 60 solo steps")),
            Status::Between(_) | Status::Asleep { .. } => Ok(()),
        }
    }

    fn progress(&self) -> Result<(), Broken> {
        if !self.rules.contains(&Rule::R5) {
            return Ok(());
        }
        for (i, thread) in self.threads.iter().enumerate() {
            let starts: &[Option<Action>] = match thread.status {
                Status::Between(None) => &[
                    Some(Action::Call(i, Mode::Read)),
                    Some(Action::Call(i, Mode::Write)),
                ],
                Status::Between(Some(mode)) => &[Some(Action::Call(i, mode))],
                Status::Running { .. } => &[None],
                Status::Asleep { .. } => &[Some(Action::Cancel(i))],
            };
            for &start in starts {
                let mut alone = self.clone();
                alone.rules = &[Rule::R5];
                if let Some(action) = start {
                    alone.apply(action)?;
                }
                alone.solo(i)?;
            }
        }
        Ok(())
    }

    fn writer_about(&self) -> bool {
        self.threads.iter().any(|t| {
            let call = match t.status {
                Status::Between(held) => return held == Some(Mode::Write),
                Status::Running { call, .. } | Status::Asleep { call } => call,
            };
            match call {
                Call::Lock(mode) => mode == Mode::Write,
                Call::Unlock { mode, released } => mode == Mode::Write && !released,
            }
        })
    }

    fn readers_share(&self) -> Result<(), Broken> {
        if !self.rules.contains(&Rule::R4) || self.writer_about() {
            return Ok(());
        }
        for (i, thread) in self.threads.iter().enumerate() {
            let mut alone = self.clone();
            alone.rules = &[];
            let cancelled = match thread.status {
                Status::Between(None) => {
                    alone.apply(Action::Call(i, Mode::Read))?;
                    false
                }
                Status::Running {
                    call: Call::Lock(Mode::Read),
                    cancelled,
                    ..
                } => cancelled,
                Status::Between(Some(_)) | Status::Running { .. } | Status::Asleep { .. } => {
                    continue;
                }
            };
            alone.solo(i)?;
            let status = alone.threads[i].status;
            let finished = status == Status::Between(Some(Mode::Read))
                || (cancelled && status == Status::Between(None));
            self.check(Rule::R4, finished, "a reader waited with no writer about")?;
        }
        Ok(())
    }

    pub fn solo_checks(&self) -> Result<(), Broken> {
        self.progress()?;
        self.readers_share()
    }
}
