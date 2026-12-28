use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use crate::monitor::{Monitor, Req};
use crate::process::Program;

pub const WORDS: usize = 1024;
pub const BUDGET: usize = 40;
pub const STEP_LIMIT: usize = 3000;
pub const SAVE_LIMIT: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    R1,
    R2,
    R3,
    R4,
    R5,
    Protocol,
}

#[derive(Clone, Debug)]
pub struct Violation {
    pub rule: Rule,
    pub what: String,
}

fn broken<T>(rule: Rule, what: impl Into<String>) -> Result<T, Violation> {
    Err(Violation {
        rule,
        what: what.into(),
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Cell {
    now: u32,
    may: BTreeSet<u32>,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            now: 0,
            may: BTreeSet::from([0]),
        }
    }
}

impl Cell {
    fn write(&mut self, value: u32) {
        self.now = value;
        self.may.insert(value);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Op {
    Load(usize),
    Store(usize, u32),
    Cas(usize, u32, u32),
    Add(usize, u32),
    Save(usize),
}

impl Op {
    fn parse(line: &str) -> Option<Self> {
        let mut tokens = line.split(' ');
        let name = tokens.next()?;
        let numbers: Vec<u32> = tokens.map(str::parse).collect::<Result<_, _>>().ok()?;
        let word = usize::try_from(*numbers.first()?).ok()?;
        if word >= WORDS {
            return None;
        }
        match (name, numbers.as_slice()) {
            ("load", [_]) => Some(Self::Load(word)),
            ("store", [_, value]) => Some(Self::Store(word, *value)),
            ("cas", [_, old, new]) => Some(Self::Cas(word, *old, *new)),
            ("add", [_, delta]) => Some(Self::Add(word, *delta)),
            ("save", [_]) => Some(Self::Save(word)),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Call {
    Start,
    Run(Req),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Process<P> {
    program: P,
    task: Option<(Call, Op)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Thread<P> {
    sent: usize,
    process: Option<Process<P>>,
    known: u32,
    last: u32,
    unresolved: Option<Req>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Cost {
    pub steps: usize,
    pub saves: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct World<P> {
    scripts: Rc<Vec<Vec<Req>>>,
    base: usize,
    fresh: P,
    memory: BTreeMap<usize, Cell>,
    threads: Vec<Thread<P>>,
    monitor: Monitor,
    put: BTreeSet<u32>,
    taken: BTreeSet<u32>,
    draining: bool,
}

impl<P: Program> World<P> {
    pub fn new(fresh: P, scripts: Vec<Vec<Req>>, base: usize) -> Self {
        assert!(scripts.len() <= 4);
        assert!(scripts.iter().all(|script| script.len() <= BUDGET));
        let threads = scripts
            .iter()
            .map(|_| Thread {
                sent: 0,
                process: None,
                known: 0,
                last: 0,
                unresolved: None,
            })
            .collect();
        Self {
            scripts: Rc::new(scripts),
            base,
            fresh,
            memory: BTreeMap::new(),
            threads,
            monitor: Monitor::new(),
            put: BTreeSet::new(),
            taken: BTreeSet::new(),
            draining: false,
        }
    }

    pub fn count(&self) -> usize {
        self.threads.len()
    }

    pub fn busy(&self, t: usize) -> bool {
        matches!(
            &self.threads[t].process,
            Some(Process { task: Some(_), .. })
        )
    }

    pub fn can_step(&self, t: usize) -> bool {
        let thread = &self.threads[t];
        match &thread.process {
            None => true,
            Some(process) => process.task.is_some() || thread.sent < self.scripts[t].len(),
        }
    }

    pub fn step(&mut self, t: usize) -> Result<(), Violation> {
        let count = self.count();
        match &self.threads[t].process {
            None => {
                let mut program = self.fresh.clone();
                let output = program.answer(&format!("start {} {count}", self.base + t));
                self.threads[t].process = Some(Process {
                    program,
                    task: None,
                });
                self.handle(t, Call::Start, &output)
            }
            Some(Process { task: None, .. }) => {
                let sent = self.threads[t].sent;
                match self.scripts[t].get(sent) {
                    Some(&req) => self.send(t, req),
                    None => Ok(()),
                }
            }
            Some(Process {
                task: Some((call, op)),
                ..
            }) => {
                let (call, op) = (*call, *op);
                let reply = self.execute(op);
                let Some(process) = &mut self.threads[t].process else {
                    return Ok(());
                };
                let output = process.program.answer(&reply);
                self.handle(t, call, &output)
            }
        }
    }

    fn send(&mut self, t: usize, req: Req) -> Result<(), Violation> {
        let thread = &mut self.threads[t];
        thread.sent += 1;
        thread.unresolved = Some(req);
        self.monitor.invoke(t, req);
        let Some(process) = &mut thread.process else {
            return Ok(());
        };
        let line = match req {
            Req::Put(value) => format!("put {value}"),
            Req::Take => "take".to_owned(),
        };
        let output = process.program.answer(&line);
        self.handle(t, Call::Run(req), &output)
    }

    fn execute(&mut self, op: Op) -> String {
        match op {
            Op::Load(word) => self.memory.get(&word).map_or(0, |c| c.now).to_string(),
            Op::Store(word, value) => {
                self.memory.entry(word).or_default().write(value);
                "ok".to_owned()
            }
            Op::Cas(word, old, new) => {
                let cell = self.memory.entry(word).or_default();
                let seen = cell.now;
                if seen == old {
                    cell.write(new);
                }
                seen.to_string()
            }
            Op::Add(word, delta) => {
                let cell = self.memory.entry(word).or_default();
                let seen = cell.now;
                cell.write(seen.wrapping_add(delta));
                seen.to_string()
            }
            Op::Save(word) => {
                let cell = self.memory.entry(word).or_default();
                cell.may = BTreeSet::from([cell.now]);
                "ok".to_owned()
            }
        }
    }

    fn handle(&mut self, t: usize, call: Call, output: &str) -> Result<(), Violation> {
        let op = Op::parse(output);
        if let Some(process) = &mut self.threads[t].process {
            process.task = op.map(|op| (call, op));
        }
        if op.is_some() {
            return Ok(());
        }
        let tokens: Vec<&str> = output.split(' ').collect();
        let number = |text: &str| {
            text.parse::<u32>()
                .map_or_else(|_| broken(Rule::Protocol, output), Ok)
        };
        match (call, tokens.as_slice()) {
            (Call::Start, ["ready", k, r]) => self.ready(t, number(k)?, number(r)?),
            (Call::Run(req @ Req::Put(_)), ["done"]) => self.done(t, req, 0),
            (Call::Run(req @ Req::Take), ["done", v]) => self.done(t, req, number(v)?),
            _ => broken(Rule::Protocol, format!("{call:?} answered {output:?}")),
        }
    }

    fn done(&mut self, t: usize, req: Req, result: u32) -> Result<(), Violation> {
        if self.draining && result == 0 && !self.put.is_subset(&self.taken) {
            return broken(Rule::R2, "a value that was put never came out");
        }
        self.record(req, result)?;
        let thread = &mut self.threads[t];
        thread.known += 1;
        thread.last = result;
        thread.unresolved = None;
        if self.monitor.took_effect(t, result) {
            Ok(())
        } else {
            broken(
                Rule::R1,
                format!("thread {t}: {req:?} cannot give {result}"),
            )
        }
    }

    fn record(&mut self, req: Req, result: u32) -> Result<(), Violation> {
        match req {
            Req::Put(value) => {
                self.put.insert(value);
            }
            Req::Take if result != 0 => {
                if !self.taken.insert(result) {
                    return broken(Rule::R1, format!("{result} was taken twice"));
                }
            }
            Req::Take => {}
        }
        Ok(())
    }

    fn ready(&mut self, t: usize, k: u32, r: u32) -> Result<(), Violation> {
        let Thread {
            known,
            last,
            unresolved,
            ..
        } = self.threads[t];
        self.threads[t].unresolved = None;
        if k < known {
            return broken(
                Rule::R2,
                format!("thread {t}: k = {k} after {known} answers"),
            );
        }
        if k == known {
            if r != last {
                return broken(Rule::R3, format!("thread {t}: r = {r}, not {last}"));
            }
            if unresolved.is_some() && !self.monitor.never_happens(t) {
                return broken(Rule::R1, format!("thread {t}: the lost request was needed"));
            }
            return Ok(());
        }
        match unresolved {
            Some(req) if k == known + 1 => {
                if matches!(req, Req::Put(_)) && r != 0 {
                    return broken(Rule::R3, format!("thread {t}: r = {r} after a put"));
                }
                self.record(req, r)?;
                self.threads[t].known = k;
                self.threads[t].last = r;
                if self.monitor.took_effect(t, r) {
                    Ok(())
                } else {
                    broken(Rule::R1, format!("thread {t}: ready {k} {r} fits no queue"))
                }
            }
            Some(_) | None => broken(Rule::R3, format!("thread {t}: k = {k} is too large")),
        }
    }

    pub fn uncertain(&self) -> Vec<(usize, Vec<u32>)> {
        self.memory
            .iter()
            .filter(|(_, cell)| cell.may.len() > 1)
            .map(|(&word, cell)| (word, cell.may.iter().copied().collect()))
            .collect()
    }

    pub fn crash(&mut self, survivors: &[(usize, u32)]) {
        for &(word, value) in survivors {
            let cell = self.memory.entry(word).or_default();
            assert!(cell.may.contains(&value));
            cell.now = value;
        }
        for thread in &mut self.threads {
            thread.process = None;
        }
    }

    fn finish(&mut self, t: usize) -> Result<Cost, Violation> {
        let mut cost = Cost::default();
        let mut counted = false;
        while let Some(Process {
            task: Some((call, op)),
            ..
        }) = &self.threads[t].process
        {
            counted = matches!(call, Call::Run(_));
            cost.saves += usize::from(matches!(op, Op::Save(_)));
            cost.steps += 1;
            if cost.steps > STEP_LIMIT {
                return broken(Rule::R4, format!("thread {t} does not finish alone"));
            }
            self.step(t)?;
        }
        if counted && cost.saves > SAVE_LIMIT {
            return broken(Rule::R5, format!("thread {t} used {} saves", cost.saves));
        }
        Ok(cost)
    }

    pub fn probe(&self, t: usize) -> Result<Cost, Violation> {
        let mut alone = self.clone();
        let thread = &alone.threads[t];
        match &thread.process {
            None => alone.step(t)?,
            Some(Process { task: None, .. }) => {
                if thread.sent < alone.scripts[t].len() {
                    alone.step(t)?;
                } else if thread.sent < BUDGET {
                    alone.send(t, Req::Take)?;
                }
            }
            Some(_) => {}
        }
        alone.finish(t)
    }

    pub fn settle_and_drain(&mut self) -> Result<(), Violation> {
        for t in 0..self.count() {
            if self.threads[t].process.is_none() {
                self.step(t)?;
            }
            self.finish(t)?;
        }
        self.draining = true;
        let mut turn = 0;
        loop {
            let count = self.count();
            let Some(t) = (0..count)
                .map(|i| (turn + i) % count)
                .find(|&t| self.threads[t].sent < BUDGET)
            else {
                return Ok(());
            };
            turn = t + 1;
            let before = self.taken.len();
            self.send(t, Req::Take)?;
            self.finish(t)?;
            if self.taken.len() == before {
                return Ok(());
            }
        }
    }
}
