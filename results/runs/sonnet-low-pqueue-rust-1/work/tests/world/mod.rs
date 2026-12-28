pub mod drive;
pub mod mutants;

use solution::Machine;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::hash::Hash;

pub trait Program: Clone + Eq + Hash + Default {
    fn answer(&mut self, line: &str) -> String;
}

impl Program for Machine {
    fn answer(&mut self, line: &str) -> String {
        Machine::answer(self, line)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Violation {
    NotAQueue,
    Lost,
    DishonestRestart,
    Blocked,
    TooManySaves,
    Garbage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Op {
    Put(u32),
    Take,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
struct Past {
    count: u32,
    last: u32,
    pending: Option<(Op, Option<u32>)>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Guess {
    queue: VecDeque<u32>,
    threads: Vec<Past>,
}

impl Guess {
    fn linearize(&self, t: usize) -> Option<Guess> {
        let (op, None) = self.threads[t].pending? else {
            return None;
        };
        let mut next = self.clone();
        let result = match op {
            Op::Put(v) => {
                next.queue.push_back(v);
                0
            }
            Op::Take => next.queue.pop_front().unwrap_or(0),
        };
        let past = &mut next.threads[t];
        past.count += 1;
        past.last = result;
        past.pending = Some((op, Some(result)));
        Some(next)
    }
}

fn close(guesses: &mut BTreeSet<Guess>) {
    let mut todo: Vec<Guess> = guesses.iter().cloned().collect();
    while let Some(guess) = todo.pop() {
        for t in 0..guess.threads.len() {
            if let Some(next) = guess.linearize(t)
                && guesses.insert(next.clone())
            {
                todo.push(next);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
struct Cell {
    saved: u32,
    later: Vec<u32>,
}

impl Cell {
    fn value(&self) -> u32 {
        *self.later.last().unwrap_or(&self.saved)
    }

    fn choices(&self) -> Vec<u32> {
        let mut all = vec![self.saved];
        for &v in &self.later {
            if !all.contains(&v) {
                all.push(v);
            }
        }
        all
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Status<P> {
    Down,
    Idle(P),
    Busy {
        program: P,
        line: String,
        op: Option<Op>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct World<P> {
    memory: BTreeMap<u32, Cell>,
    threads: Vec<Status<P>>,
    guesses: BTreeSet<Guess>,
    pub issued: Vec<u32>,
    answered: Vec<u32>,
    pub crashes: u32,
    exact: bool,
    wrote: Vec<bool>,
}

impl<P: Program> World<P> {
    pub fn new(n: usize, exact: bool) -> Self {
        let guess = Guess {
            queue: VecDeque::new(),
            threads: vec![Past::default(); n],
        };
        World {
            memory: BTreeMap::new(),
            threads: vec![Status::Down; n],
            guesses: BTreeSet::from([guess]),
            issued: vec![0; n],
            answered: vec![0; n],
            crashes: 0,
            exact,
            wrote: vec![false; n],
        }
    }

    pub fn size(&self) -> usize {
        self.threads.len()
    }

    pub fn is_down(&self, t: usize) -> bool {
        matches!(self.threads[t], Status::Down)
    }

    pub fn is_busy(&self, t: usize) -> bool {
        matches!(self.threads[t], Status::Busy { .. })
    }

    pub fn start(&mut self, t: usize) {
        assert!(self.is_down(t));
        let mut program = P::default();
        let line = program.answer(&format!("start {t} {}", self.size()));
        self.threads[t] = Status::Busy {
            program,
            line,
            op: None,
        };
    }

    pub fn request(&mut self, t: usize, op: Op) {
        let Status::Idle(mut program) = self.threads[t].clone() else {
            panic!("thread is not idle");
        };
        let line = program.answer(&match op {
            Op::Put(v) => format!("put {v}"),
            Op::Take => "take".to_owned(),
        });
        self.issued[t] += 1;
        self.wrote[t] = false;
        self.guesses = std::mem::take(&mut self.guesses)
            .into_iter()
            .map(|mut g| {
                g.threads[t].pending = Some((op, None));
                g
            })
            .collect();
        self.close_if_exact();
        self.threads[t] = Status::Busy {
            program,
            line,
            op: Some(op),
        };
    }

    pub fn step(&mut self, t: usize) -> Result<bool, Violation> {
        let Status::Busy {
            mut program,
            line,
            op,
        } = std::mem::replace(&mut self.threads[t], Status::Down)
        else {
            panic!("thread is not busy");
        };
        let words: Vec<&str> = line.split(' ').collect();
        let number = |s: &str| s.parse::<u32>().map_err(|_| Violation::Garbage);
        let reply = match words.as_slice() {
            ["load", w] => self.read(number(w)?)?.to_string(),
            ["store", w, v] => {
                self.write(number(w)?, number(v)?);
                self.wrote(t);
                "ok".to_owned()
            }
            ["cas", w, old, new] => {
                let w = number(w)?;
                let seen = self.read(w)?;
                if seen == number(old)? {
                    self.write(w, number(new)?);
                    self.wrote(t);
                }
                seen.to_string()
            }
            ["add", w, d] => {
                let w = number(w)?;
                let seen = self.read(w)?;
                self.write(w, seen.wrapping_add(number(d)?));
                self.wrote(t);
                seen.to_string()
            }
            ["save", w] => {
                let w = number(w)?;
                let value = self.read(w)?;
                self.memory.insert(
                    w,
                    Cell {
                        saved: value,
                        later: Vec::new(),
                    },
                );
                "ok".to_owned()
            }
            ["ready", k, r] if op.is_none() => {
                self.ready(t, number(k)?, number(r)?)?;
                self.threads[t] = Status::Idle(program);
                return Ok(true);
            }
            ["done"] if matches!(op, Some(Op::Put(_))) => {
                self.done(t, 0)?;
                self.threads[t] = Status::Idle(program);
                return Ok(true);
            }
            ["done", v] if op == Some(Op::Take) => {
                self.done(t, number(v)?)?;
                self.threads[t] = Status::Idle(program);
                return Ok(true);
            }
            _ => return Err(Violation::Garbage),
        };
        let line = program.answer(&reply);
        self.threads[t] = Status::Busy { program, line, op };
        Ok(false)
    }

    fn read(&self, w: u32) -> Result<u32, Violation> {
        if w >= 1024 {
            return Err(Violation::Garbage);
        }
        Ok(self.memory.get(&w).map_or(0, Cell::value))
    }

    fn write(&mut self, w: u32, v: u32) {
        let cell = self.memory.entry(w).or_default();
        if cell.value() != v {
            cell.later.push(v);
        }
    }

    fn done(&mut self, t: usize, result: u32) -> Result<(), Violation> {
        if !self.wrote[t] {
            self.may_take_effect(t);
        }
        self.guesses
            .retain(|g| g.threads[t].pending.is_some_and(|(_, r)| r == Some(result)));
        if self.guesses.is_empty() {
            return Err(if self.crashes == 0 {
                Violation::NotAQueue
            } else {
                Violation::Lost
            });
        }
        self.answered[t] += 1;
        self.settle(t);
        Ok(())
    }

    fn ready(&mut self, t: usize, k: u32, r: u32) -> Result<(), Violation> {
        self.guesses
            .retain(|g| g.threads[t].count == k && g.threads[t].last == r);
        if self.guesses.is_empty() {
            return Err(if k < self.answered[t] {
                Violation::Lost
            } else {
                Violation::DishonestRestart
            });
        }
        self.answered[t] = k;
        self.settle(t);
        Ok(())
    }

    fn settle(&mut self, t: usize) {
        self.guesses = std::mem::take(&mut self.guesses)
            .into_iter()
            .map(|mut g| {
                g.threads[t].pending = None;
                g
            })
            .collect();
        self.close_if_exact();
    }

    fn close_if_exact(&mut self) {
        if self.exact {
            close(&mut self.guesses);
        }
    }

    fn wrote(&mut self, t: usize) {
        self.wrote[t] = true;
        self.may_take_effect(t);
    }

    fn may_take_effect(&mut self, t: usize) {
        if !self.exact {
            let more: Vec<Guess> = self.guesses.iter().filter_map(|g| g.linearize(t)).collect();
            self.guesses.extend(more);
        }
    }

    pub fn loss_choices(&self) -> Vec<(u32, Vec<u32>)> {
        self.memory
            .iter()
            .filter(|(_, c)| !c.later.is_empty())
            .map(|(&w, c)| (w, c.choices()))
            .collect()
    }

    pub fn crash(&mut self, mut pick: impl FnMut(u32, &[u32]) -> u32) {
        for (w, choices) in self.loss_choices() {
            let value = pick(w, &choices);
            let cell = self.memory.entry(w).or_default();
            cell.later.clear();
            if value != cell.saved {
                cell.later.push(value);
            }
        }
        self.threads.fill(Status::Down);
        self.crashes += 1;
    }

    pub fn solo(&self, t: usize) -> Result<(), Violation> {
        let mut world = self.clone();
        let counts_saves = matches!(&world.threads[t], Status::Busy { op: Some(_), .. });
        let mut saves = 0;
        for _ in 0..3000 {
            if let Status::Busy { line, .. } = &world.threads[t]
                && line.starts_with("save ")
            {
                saves += 1;
            }
            if counts_saves && saves > 10 {
                return Err(Violation::TooManySaves);
            }
            if world.step(t)? {
                return Ok(());
            }
        }
        Err(Violation::Blocked)
    }
}
