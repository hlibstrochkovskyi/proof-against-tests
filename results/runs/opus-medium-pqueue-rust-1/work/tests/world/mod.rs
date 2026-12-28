pub mod judge;
pub mod search;

use std::collections::{BTreeMap, BTreeSet};

use judge::{Broken, Judge, Req};
use solution::Machine;

pub const STEP_LIMIT: u32 = 3000;
pub const SAVE_LIMIT: u32 = 10;
const WORDS: u16 = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Bug {
    None,
    OverwritesInsteadOfCas,
    SkipsOwnSave,
    SkipsSavingPrevious,
    SkipsSaveInStart,
    SkipsSealInStart,
    CountsOneTooMany,
    WaitsForWriterToSave,
    SavesSixTimes,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Op {
    Load(u16),
    Store(u16, u32),
    Cas(u16, u32, u32),
    Add(u16, u32),
    Save(u16),
}

fn word(token: &str) -> Option<u16> {
    token.parse().ok().filter(|w| *w < WORDS)
}

impl Op {
    fn parse(line: &str) -> Option<Self> {
        let tokens: Vec<&str> = line.split(' ').collect();
        Some(match tokens[..] {
            ["load", w] => Self::Load(word(w)?),
            ["store", w, v] => Self::Store(word(w)?, v.parse().ok()?),
            ["cas", w, old, new] => Self::Cas(word(w)?, old.parse().ok()?, new.parse().ok()?),
            ["add", w, d] => Self::Add(word(w)?, d.parse().ok()?),
            ["save", w] => Self::Save(word(w)?),
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Cell {
    now: u32,
    survivors: BTreeSet<u32>,
    writer: Option<usize>,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            now: 0,
            survivors: BTreeSet::from([0]),
            writer: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Phase {
    Down,
    Starting(Op),
    Idle,
    Busy(Req, Op),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Thread {
    machine: Machine,
    phase: Phase,
    plan: Vec<Req>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Stepped { saves: u32 },
    Answered { value: Option<u32>, saves: u32 },
    Finished,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct World {
    bug: Bug,
    cells: BTreeMap<u16, Cell>,
    threads: Vec<Thread>,
    judge: Judge,
}

impl World {
    pub fn new(bug: Bug, judge: Judge, plans: &[Vec<Req>]) -> Self {
        let threads = plans
            .iter()
            .map(|plan| Thread {
                machine: Machine::new(),
                phase: Phase::Down,
                plan: plan.iter().rev().copied().collect(),
            })
            .collect();
        Self {
            bug,
            cells: BTreeMap::new(),
            threads,
            judge,
        }
    }

    pub fn len(&self) -> usize {
        self.threads.len()
    }

    pub fn finished(&self, thread: usize) -> bool {
        let t = &self.threads[thread];
        t.phase == Phase::Idle && t.plan.is_empty()
    }

    fn verdict(&self) -> Result<(), Broken> {
        self.judge.verdict()
    }

    pub fn step(&mut self, thread: usize) -> Result<Event, Broken> {
        match self.threads[thread].phase {
            Phase::Down => {
                let line = format!("start {thread} {}", self.threads.len());
                self.threads[thread].machine = Machine::new();
                self.tell(thread, &line, None)
            }
            Phase::Idle => {
                let Some(request) = self.threads[thread].plan.pop() else {
                    return Ok(Event::Finished);
                };
                self.judge.sent(thread, request);
                let line = match request {
                    Req::Put(value) => format!("put {value}"),
                    Req::Take => "take".to_owned(),
                };
                self.tell(thread, &line, Some(request))
            }
            Phase::Starting(op) => self.perform(thread, op, None),
            Phase::Busy(request, op) => self.perform(thread, op, Some(request)),
        }
    }

    fn perform(&mut self, thread: usize, op: Op, request: Option<Req>) -> Result<Event, Broken> {
        let mut saves = 0;
        let reply = match op {
            Op::Load(w) => self.value(w).to_string(),
            Op::Store(w, v) => {
                self.write(thread, w, v);
                "ok".to_owned()
            }
            Op::Cas(w, old, new) => {
                let seen = self.value(w);
                if self.bug == Bug::OverwritesInsteadOfCas {
                    self.write(thread, w, new);
                    old.to_string()
                } else {
                    if seen == old {
                        self.write(thread, w, new);
                    }
                    seen.to_string()
                }
            }
            Op::Add(w, d) => {
                let seen = self.value(w);
                self.write(thread, w, seen.wrapping_add(d));
                seen.to_string()
            }
            Op::Save(w) => {
                saves = if self.bug == Bug::SavesSixTimes { 6 } else { 1 };
                let cell = self.cells.get(&w).cloned().unwrap_or_default();
                let mine = cell.writer == Some(thread);
                let dirty = cell.survivors.len() > 1;
                if self.bug == Bug::WaitsForWriterToSave && dirty && !mine {
                    return Ok(Event::Stepped { saves: 0 });
                }
                let skipped = match self.bug {
                    Bug::SkipsOwnSave => request.is_some() && mine,
                    Bug::SkipsSavingPrevious => request.is_some() && !mine,
                    Bug::SkipsSaveInStart => request.is_none() && cell.now != 0,
                    Bug::SkipsSealInStart => request.is_none() && cell.now == 0,
                    Bug::None
                    | Bug::OverwritesInsteadOfCas
                    | Bug::CountsOneTooMany
                    | Bug::WaitsForWriterToSave
                    | Bug::SavesSixTimes => false,
                };
                if !skipped {
                    self.save(w);
                }
                "ok".to_owned()
            }
        };
        match self.tell(thread, &reply, request)? {
            Event::Stepped { .. } => Ok(Event::Stepped { saves }),
            Event::Answered { value, .. } => Ok(Event::Answered { value, saves }),
            Event::Finished => Ok(Event::Finished),
        }
    }

    fn value(&self, w: u16) -> u32 {
        self.cells.get(&w).map_or(0, |cell| cell.now)
    }

    fn write(&mut self, thread: usize, w: u16, value: u32) {
        let cell = self.cells.entry(w).or_default();
        cell.now = value;
        cell.survivors.insert(value);
        cell.writer = Some(thread);
        self.judge.wrote(thread, w);
    }

    fn save(&mut self, w: u16) {
        if self.value(w) == 0 {
            self.cells.remove(&w);
        } else if let Some(cell) = self.cells.get_mut(&w) {
            cell.survivors = BTreeSet::from([cell.now]);
        }
    }

    fn tell(&mut self, thread: usize, line: &str, request: Option<Req>) -> Result<Event, Broken> {
        let said = self.threads[thread].machine.answer(line);
        let tokens: Vec<&str> = said.split(' ').collect();
        let number = |token: &str| token.parse::<u32>().map_err(|_| Broken::Protocol);
        let event = match (&tokens[..], request) {
            (["ready", k, r], None) => {
                let extra = u32::from(self.bug == Bug::CountsOneTooMany);
                self.judge.ready(thread, number(k)? + extra, number(r)?)?;
                Event::Answered {
                    value: None,
                    saves: 0,
                }
            }
            (["done"], Some(Req::Put(_))) => {
                self.judge.answered(thread, 0)?;
                Event::Answered {
                    value: None,
                    saves: 0,
                }
            }
            (["done", v], Some(Req::Take)) => {
                let value = number(v)?;
                self.judge.answered(thread, value)?;
                Event::Answered {
                    value: Some(value),
                    saves: 0,
                }
            }
            _ => {
                let op = Op::parse(&said).ok_or(Broken::Protocol)?;
                self.threads[thread].phase =
                    request.map_or(Phase::Starting(op), |r| Phase::Busy(r, op));
                return Ok(Event::Stepped { saves: 0 });
            }
        };
        self.threads[thread].phase = Phase::Idle;
        Ok(event)
    }

    fn lose_power(&mut self) {
        for thread in &mut self.threads {
            thread.phase = Phase::Down;
            thread.machine = Machine::new();
        }
    }

    pub fn crash(&mut self, seed: u64) {
        self.lose_power();
        for (w, cell) in &mut self.cells {
            let bits = seed.rotate_right(u32::from(*w)) & 0xffff;
            let pick = usize::try_from(bits).unwrap() % cell.survivors.len();
            cell.now = *cell.survivors.iter().nth(pick).unwrap();
        }
    }

    pub fn every_crash(&self) -> Vec<Self> {
        let mut base = self.clone();
        base.lose_power();
        let mut worlds = vec![base];
        for (w, cell) in &self.cells {
            if cell.survivors.len() > 1 {
                worlds = worlds
                    .iter()
                    .flat_map(|world| {
                        cell.survivors.iter().map(|&value| {
                            let mut next = world.clone();
                            next.cells.entry(*w).or_default().now = value;
                            next
                        })
                    })
                    .collect();
            }
        }
        worlds
    }

    fn run_until_answer(&mut self, thread: usize) -> Result<Option<u32>, Broken> {
        let starting = matches!(self.threads[thread].phase, Phase::Down | Phase::Starting(_));
        let (mut steps, mut saves) = (0, 0);
        loop {
            let event = self.step(thread)?;
            let answer = match event {
                Event::Finished => return Err(Broken::Protocol),
                Event::Answered { value, saves: more } => {
                    saves += more;
                    Some(value)
                }
                Event::Stepped { saves: more } => {
                    saves += more;
                    None
                }
            };
            steps += 1;
            if steps > STEP_LIMIT {
                return Err(Broken::Blocked);
            }
            if !starting && saves > SAVE_LIMIT {
                return Err(Broken::TooManySaves);
            }
            if let Some(value) = answer {
                return Ok(value);
            }
        }
    }

    pub fn alone(&self, thread: usize, extra_takes: usize) -> Result<(), Broken> {
        let mut world = self.clone();
        if world.threads[thread].phase != Phase::Idle {
            world.run_until_answer(thread)?;
        }
        if world.threads[thread].phase != Phase::Idle {
            return Err(Broken::Protocol);
        }
        if !world.threads[thread].plan.is_empty() {
            world.run_until_answer(thread)?;
        }
        for _ in 0..extra_takes {
            world.threads[thread].plan = vec![Req::Take];
            if world.run_until_answer(thread)? == Some(0) {
                break;
            }
        }
        Ok(())
    }

    pub fn finish_everything(&mut self) -> Result<(), Broken> {
        let mut budget = STEP_LIMIT * 200;
        while (0..self.len()).any(|t| !self.finished(t)) {
            for t in 0..self.len() {
                self.step(t)?;
            }
            budget = budget.checked_sub(1).ok_or(Broken::Blocked)?;
        }
        self.verdict()
    }
}
