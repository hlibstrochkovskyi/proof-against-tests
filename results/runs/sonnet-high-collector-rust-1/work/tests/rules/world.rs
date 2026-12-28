use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};

use solution::Machine;

pub const WORDS: usize = 128;
const HOLD_LIMIT: u32 = 6;
const APP_STEP_LIMIT: u32 = 40;
pub const COLLECT_STEP_LIMIT: u32 = 4000;
const PAUSE_GAP_LIMIT: u32 = 1500;

pub trait Program: Clone + Hash {
    fn answer(&mut self, line: &str) -> String;
}

impl Program for Machine {
    fn answer(&mut self, line: &str) -> String {
        Machine::answer(self, line)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Rule {
    R1,
    R2,
    R3,
    R4,
    R5,
    Protocol,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Violation {
    pub rule: Rule,
    pub what: &'static str,
}

pub fn require(holds: bool, rule: Rule, what: &'static str) -> Result<(), Violation> {
    if holds {
        Ok(())
    } else {
        Err(Violation { rule, what })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Request {
    Read(u8, u8),
    Write(u8, u8, u8),
    New,
    Drop(u8),
    Rest,
    Collect,
}

impl Request {
    fn line(self) -> String {
        match self {
            Self::Read(o, f) => format!("read {o} {f}"),
            Self::Write(o, f, v) => format!("write {o} {f} {v}"),
            Self::New => "new".to_owned(),
            Self::Drop(o) => format!("drop {o}"),
            Self::Rest => "rest".to_owned(),
            Self::Collect => "collect".to_owned(),
        }
    }

    fn arguments(self) -> u32 {
        match self {
            Self::Read(o, _) | Self::Drop(o) => bit(o),
            Self::Write(o, _, v) => bit(o) | bit(v),
            Self::New | Self::Rest | Self::Collect => 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Op {
    Load(usize),
    Store(usize, u32),
    Get(u8, u8),
    Put(u8, u8, u8),
    Take,
    Free(u8),
    Pause,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Output {
    Op(Op),
    Done(Option<u8>),
}

fn bit(object: u8) -> u32 {
    if object == 0 { 0 } else { 1 << (object - 1) }
}

pub fn members(set: u32) -> impl Iterator<Item = u8> {
    (1..=16_u8).filter(move |&o| set & bit(o) != 0)
}

fn parse(line: &str, objects: u8) -> Option<Output> {
    let tokens: Vec<&str> = line.split(' ').collect();
    let number = |t: &str| t.parse::<u32>().ok().filter(|n| n.to_string() == t);
    let word = |t: &str| {
        number(t)
            .and_then(|n| usize::try_from(n).ok())
            .filter(|&w| w < WORDS)
    };
    let small = |t: &str| number(t).and_then(|n| u8::try_from(n).ok());
    let reference = |t: &str| small(t).filter(|&o| o <= objects);
    let object = |t: &str| reference(t).filter(|&o| o != 0);
    let field = |t: &str| small(t).filter(|&f| f < 2);
    Some(match tokens.as_slice() {
        ["load", w] => Output::Op(Op::Load(word(w)?)),
        ["store", w, v] => Output::Op(Op::Store(word(w)?, number(v)?)),
        ["get", o, f] => Output::Op(Op::Get(object(o)?, field(f)?)),
        ["put", o, f, v] => Output::Op(Op::Put(object(o)?, field(f)?, reference(v)?)),
        ["take"] => Output::Op(Op::Take),
        ["free", o] => Output::Op(Op::Free(object(o)?)),
        ["pause"] => Output::Op(Op::Pause),
        ["done"] => Output::Done(None),
        ["done", v] => Output::Done(Some(reference(v)?)),
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, Hash)]
struct Active {
    request: Request,
    op: Op,
    steps: u32,
    seen: u32,
    lost: u32,
    values: u32,
    puts: u8,
}

#[derive(Clone, Debug, Hash)]
struct Thread<P> {
    program: P,
    held: u32,
    active: Option<Active>,
}

#[derive(Clone, Debug, Hash)]
pub struct World<P> {
    objects: u8,
    words: [u32; WORDS],
    allocated: u32,
    fields: [[u8; 2]; 16],
    threads: Vec<Thread<P>>,
    owed_before: u32,
    owed_now: u32,
    quiet: u32,
    collects: u32,
}

impl<P: Program> World<P> {
    pub fn new(app: &P, collector: P, apps: u8, objects: u8) -> Self {
        let mut threads: Vec<Thread<P>> = (0..apps)
            .map(|i| {
                let mut program = app.clone();
                let answer = program.answer(&format!("app {i} {apps} {objects}"));
                assert_eq!(answer, "done");
                Thread {
                    program,
                    held: bit(1),
                    active: None,
                }
            })
            .collect();
        let mut program = collector;
        let answer = program.answer(&format!("collector {apps} {objects}"));
        assert_eq!(answer, "done");
        threads.push(Thread {
            program,
            held: 0,
            active: None,
        });
        Self {
            objects,
            words: [0; WORDS],
            allocated: bit(1),
            fields: [[0; 2]; 16],
            threads,
            owed_before: 0,
            owed_now: 0,
            quiet: 0,
            collects: 0,
        }
    }

    pub fn threads(&self) -> usize {
        self.threads.len()
    }

    pub fn collector(&self) -> usize {
        self.threads.len() - 1
    }

    pub fn is_idle(&self, t: usize) -> bool {
        self.threads[t].active.is_none()
    }

    pub fn collects(&self) -> u32 {
        self.collects
    }

    fn fingerprint(&self, left: [u8; 4]) -> u64 {
        let mut timeless = self.clone();
        timeless.quiet = 0;
        let collector = timeless.collector();
        if let Some(active) = &mut timeless.threads[collector].active {
            active.steps = 0;
        }
        let mut hasher = DefaultHasher::new();
        timeless.hash(&mut hasher);
        left.hash(&mut hasher);
        hasher.finish()
    }

    fn field(&self, o: u8, f: u8) -> u8 {
        self.fields[usize::from(o - 1)][usize::from(f)]
    }

    fn closure(&self, roots: u32) -> u32 {
        let mut live = roots;
        loop {
            let next = members(live).fold(live, |set, o| {
                set | bit(self.field(o, 0)) | bit(self.field(o, 1))
            });
            if next == live {
                return live;
            }
            live = next;
        }
    }

    fn held(&self) -> u32 {
        self.threads.iter().fold(0, |set, t| set | t.held)
    }

    fn garbage(&self) -> u32 {
        let roots = self
            .threads
            .iter()
            .fold(self.held(), |set, t| set | t.active.map_or(0, |a| a.seen));
        self.allocated & !self.closure(roots)
    }

    fn takes_pending(&self) -> u32 {
        let waiting = self
            .threads
            .iter()
            .filter(|t| t.active.is_some_and(|a| a.op == Op::Take))
            .count();
        u32::try_from(waiting).unwrap()
    }

    pub fn takeable(&self) -> Vec<u8> {
        (1..=self.objects)
            .filter(|&o| self.allocated & bit(o) == 0)
            .collect()
    }

    pub fn requests(&self, t: usize) -> Vec<Request> {
        if t == self.collector() {
            return vec![Request::Collect];
        }
        let held = self.threads[t].held;
        let room = held.count_ones() < HOLD_LIMIT;
        let free = u32::from(self.objects) - self.allocated.count_ones();
        let mut all = vec![Request::Rest];
        if room && free > self.takes_pending() {
            all.push(Request::New);
        }
        for o in members(held) {
            for f in 0..2 {
                if room {
                    all.push(Request::Read(o, f));
                }
                for v in std::iter::once(0).chain(members(held)) {
                    all.push(Request::Write(o, f, v));
                }
            }
            if o != 1 {
                all.push(Request::Drop(o));
            }
        }
        all
    }

    pub fn start(&mut self, t: usize, request: Request) -> Result<(), Violation> {
        assert!(self.is_idle(t));
        if request == Request::Collect {
            self.owed_now = self.garbage();
        }
        if let Request::Drop(o) = request {
            self.threads[t].held &= !bit(o);
        }
        let values = match request {
            Request::Read(o, f) => 1 << self.field(o, f),
            Request::Write(..)
            | Request::New
            | Request::Drop(_)
            | Request::Rest
            | Request::Collect => 0,
        };
        let output = self.ask(t, &request.line())?;
        self.proceed(
            t,
            Active {
                request,
                op: Op::Pause,
                steps: 0,
                seen: request.arguments(),
                lost: 0,
                values,
                puts: 0,
            },
            output,
        )
    }

    fn ask(&mut self, t: usize, line: &str) -> Result<Output, Violation> {
        let answer = self.threads[t].program.answer(line);
        parse(&answer, self.objects).ok_or(Violation {
            rule: Rule::Protocol,
            what: "unreadable output",
        })
    }

    fn proceed(&mut self, t: usize, mut active: Active, output: Output) -> Result<(), Violation> {
        match output {
            Output::Op(op) => {
                active.op = op;
                self.threads[t].active = Some(active);
                Ok(())
            }
            Output::Done(value) => {
                self.threads[t].active = None;
                self.finish(t, active, value)
            }
        }
    }

    fn finish(&mut self, t: usize, active: Active, value: Option<u8>) -> Result<(), Violation> {
        let returns_value = matches!(active.request, Request::Read(..) | Request::New);
        require(
            value.is_some() == returns_value,
            Rule::Protocol,
            "answer of the wrong shape",
        )?;
        match active.request {
            Request::Read(..) => {
                let v = value.unwrap();
                require(
                    active.values & (1 << v) != 0,
                    Rule::R3,
                    "read a value the field did not have",
                )?;
                self.receive(t, active, v)
            }
            Request::New => {
                let v = value.unwrap();
                require(v != 0, Rule::R1, "new answered nothing")?;
                require(active.seen & bit(v) != 0, Rule::R1, "new answered untaken")?;
                self.receive(t, active, v)
            }
            Request::Write(..) => require(active.puts == 1, Rule::R3, "write did not write once"),
            Request::Collect => {
                require(self.owed_before == 0, Rule::R2, "old garbage survived")?;
                self.owed_before = self.owed_now;
                self.owed_now = 0;
                self.collects += 1;
                Ok(())
            }
            Request::Drop(_) | Request::Rest => Ok(()),
        }
    }

    fn receive(&mut self, t: usize, active: Active, v: u8) -> Result<(), Violation> {
        require(
            active.lost & bit(v) == 0,
            Rule::R1,
            "answered a freed object",
        )?;
        require(
            v == 0 || self.allocated & bit(v) != 0,
            Rule::R1,
            "answered a free object",
        )?;
        self.threads[t].held |= bit(v);
        Ok(())
    }

    fn fields_changed(&mut self) {
        for t in 0..self.threads.len() {
            if let Some(mut active) = self.threads[t].active
                && let Request::Read(o, f) = active.request
            {
                active.values |= 1 << self.field(o, f);
                self.threads[t].active = Some(active);
            }
        }
    }

    pub fn step(&mut self, t: usize, take: usize) -> Result<(), Violation> {
        let mut active = self.threads[t].active.unwrap();
        let is_collector = t == self.collector();
        active.steps += 1;
        if is_collector {
            self.quiet += 1;
            require(
                self.quiet <= PAUSE_GAP_LIMIT,
                Rule::R5,
                "too long without pause",
            )?;
        } else {
            require(active.steps <= APP_STEP_LIMIT, Rule::R4, "app waits")?;
        }
        let reply = match active.op {
            Op::Load(w) => self.words[w].to_string(),
            Op::Store(w, v) => {
                self.words[w] = v;
                "ok".to_owned()
            }
            Op::Get(o, f) => {
                let v = self.field(o, f);
                active.seen |= bit(v);
                v.to_string()
            }
            Op::Put(o, f, v) => {
                require(
                    active.request == Request::Write(o, f, v) && active.puts == 0,
                    Rule::R3,
                    "field changed by something else than its write",
                )?;
                active.puts = 1;
                self.fields[usize::from(o - 1)][usize::from(f)] = v;
                self.threads[t].active = Some(active);
                self.fields_changed();
                active = self.threads[t].active.unwrap();
                "ok".to_owned()
            }
            Op::Take => {
                require(
                    active.request == Request::New,
                    Rule::Protocol,
                    "take outside new",
                )?;
                let free = self.takeable();
                require(!free.is_empty(), Rule::Protocol, "took twice")?;
                let o = free[take % free.len()];
                self.allocated |= bit(o);
                active.seen |= bit(o);
                o.to_string()
            }
            Op::Free(o) => {
                require(is_collector, Rule::Protocol, "app used free")?;
                require(
                    self.allocated & bit(o) != 0,
                    Rule::R1,
                    "freed a free object",
                )?;
                require(
                    self.closure(self.held()) & bit(o) == 0,
                    Rule::R1,
                    "freed a live object",
                )?;
                self.allocated &= !bit(o);
                self.fields[usize::from(o - 1)] = [0; 2];
                self.owed_before &= !bit(o);
                self.owed_now &= !bit(o);
                for thread in &mut self.threads {
                    if let Some(other) = &mut thread.active {
                        other.lost |= other.seen & bit(o);
                    }
                }
                self.fields_changed();
                "ok".to_owned()
            }
            Op::Pause => {
                require(is_collector, Rule::Protocol, "app used pause")?;
                self.quiet = 0;
                "ok".to_owned()
            }
        };
        let output = self.ask(t, &reply)?;
        self.proceed(t, active, output)
    }

    pub fn finish_request(&mut self, t: usize) -> Result<(), Violation> {
        for _ in 0..=COLLECT_STEP_LIMIT {
            if self.is_idle(t) {
                return Ok(());
            }
            self.step(t, 0)?;
        }
        require(false, Rule::R5, "request never finished")
    }

    pub fn run(&mut self, t: usize, request: Request) -> Result<(), Violation> {
        self.start(t, request)?;
        self.finish_request(t)
    }

    pub fn settle(&mut self) -> Result<(), Violation> {
        for t in 0..self.threads() {
            self.finish_request(t)?;
        }
        let collector = self.collector();
        self.run(collector, Request::Collect)?;
        self.run(collector, Request::Collect)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    pub requests: [u8; 3],
    pub collects: u8,
    pub fields: u8,
}

pub type Move = (usize, Option<Request>, usize);

pub struct Explorer {
    bounds: Bounds,
    visited: HashSet<u64>,
    pub path: Vec<Move>,
}

impl Explorer {
    pub fn new(bounds: Bounds) -> Self {
        Self {
            bounds,
            visited: HashSet::new(),
            path: Vec::new(),
        }
    }

    pub fn states(&self) -> usize {
        self.visited.len()
    }

    fn in_bounds(&self, request: Request) -> bool {
        match request {
            Request::Read(_, f) | Request::Write(_, f, _) => f < self.bounds.fields,
            Request::New | Request::Drop(_) | Request::Collect => true,
            Request::Rest => false,
        }
    }

    pub fn explore<P: Program>(&mut self, world: &World<P>) -> Result<(), Violation> {
        let mut left = [0_u8; 4];
        let apps = world.collector();
        left[..apps].copy_from_slice(&self.bounds.requests[..apps]);
        left[apps] = self.bounds.collects;
        self.visit(world, left)
    }

    fn visit<P: Program>(&mut self, world: &World<P>, left: [u8; 4]) -> Result<(), Violation> {
        if !self.visited.insert(world.fingerprint(left)) {
            return Ok(());
        }
        for t in 0..world.threads() {
            if world.is_idle(t) {
                if left[t] == 0 {
                    continue;
                }
                let mut fewer = left;
                fewer[t] -= 1;
                for request in world.requests(t) {
                    if !self.in_bounds(request) {
                        continue;
                    }
                    let mut next = world.clone();
                    self.path.push((t, Some(request), 0));
                    next.start(t, request)?;
                    if next.is_idle(t) {
                        self.visit(&next, fewer)?;
                        self.path.pop();
                    } else {
                        self.step_and_visit(&next, t, fewer)?;
                        self.path.pop();
                    }
                }
            } else {
                self.step_and_visit(world, t, left)?;
            }
        }
        Ok(())
    }

    fn step_and_visit<P: Program>(
        &mut self,
        world: &World<P>,
        t: usize,
        left: [u8; 4],
    ) -> Result<(), Violation> {
        let choices = if world.threads[t].active.is_some_and(|a| a.op == Op::Take) {
            world.takeable().len()
        } else {
            1
        };
        for take in 0..choices {
            let mut next = world.clone();
            self.path.push((t, None, take));
            next.step(t, take)?;
            self.visit(&next, left)?;
            self.path.pop();
        }
        Ok(())
    }
}
