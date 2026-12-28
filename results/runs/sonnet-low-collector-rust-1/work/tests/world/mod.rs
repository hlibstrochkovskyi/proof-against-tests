#![allow(
    dead_code,
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::wildcard_enum_match_arm,
    clippy::many_single_char_names,
    clippy::collapsible_if
)]

use solution::{AppId, Machine, Word};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Rule {
    R1,
    R2,
    R3,
    R4,
    R5,
}

#[derive(Debug)]
pub struct Violation {
    pub rule: Rule,
    pub what: &'static str,
}

fn ensure(holds: bool, rule: Rule, what: &'static str) -> Result<(), Violation> {
    if holds {
        Ok(())
    } else {
        Err(Violation { rule, what })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mutant {
    None,
    NoShades,
    NoGrace,
    HiddenRoots,
    NeverFree,
    Unregistered,
    WrongPut,
    DoublePut,
    AppWaits,
    CollectorStuck,
    BusyWait,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Request {
    Read(u8, u8),
    Write(u8, u8, u8),
    New,
    Drop(u8),
    Rest,
}

impl Request {
    fn line(self) -> String {
        match self {
            Request::Read(o, f) => format!("read {o} {f}"),
            Request::Write(o, f, v) => format!("write {o} {f} {v}"),
            Request::New => "new".into(),
            Request::Drop(o) => format!("drop {o}"),
            Request::Rest => "rest".into(),
        }
    }
}

type Set = u32;

fn bit(o: u8) -> Set {
    1 << o
}

fn members(set: Set) -> impl Iterator<Item = u8> {
    (1..=16).filter(move |&o| set & bit(o) != 0)
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Flight {
    request: Request,
    op: String,
    steps: u32,
    seen: Set,
    poisoned: Set,
    values: Set,
    puts: u8,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct AppThread {
    machine: Machine,
    holds: Set,
    flight: Option<Flight>,
    budget: u32,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Collect {
    op: String,
    steps: u32,
    quiet: u32,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct World {
    apps: Vec<AppThread>,
    collector: Machine,
    collect: Option<Collect>,
    collects_left: u32,
    words: [u32; 128],
    heap: [Option<[u8; 2]>; 17],
    objects: u8,
    due: Set,
    fresh: Set,
    fair: bool,
    mutant: Mutant,
    pub freed: u32,
}

#[derive(Clone, Copy, Debug)]
pub enum Act {
    Start(usize, Request),
    Step(usize, u8),
    Collect,
    Collector,
}

fn numbers(text: &str) -> Vec<u32> {
    text.split(' ').filter_map(|t| t.parse().ok()).collect()
}

fn word_of(make: impl Fn(AppId) -> Word, index: u32) -> bool {
    (0..=4).any(|a| AppId::new(a).is_some_and(|a| make(a).index() == index))
}

impl World {
    pub fn new(
        apps: u8,
        objects: u8,
        budget: u32,
        collects: u32,
        fair: bool,
        mutant: Mutant,
    ) -> World {
        let mut collector = Machine::new();
        assert_eq!(
            collector.answer(&format!("collector {apps} {objects}")),
            "done"
        );
        let apps = (0..apps)
            .map(|i| {
                let mut machine = Machine::new();
                let hello = format!("app {} {apps} {objects}", i + 1);
                assert_eq!(machine.answer(&hello), "done");
                AppThread {
                    machine,
                    holds: bit(1),
                    flight: None,
                    budget,
                }
            })
            .collect();
        let mut heap = [None; 17];
        heap[1] = Some([0, 0]);
        World {
            apps,
            collector,
            collect: None,
            collects_left: collects,
            words: [0; 128],
            heap,
            objects,
            due: 0,
            fresh: 0,
            fair,
            mutant,
            freed: 0,
        }
    }

    pub fn threads(&self) -> usize {
        self.apps.len() + 1
    }

    pub fn refill(&mut self, budget: u32, collects: u32) {
        for app in &mut self.apps {
            app.budget = budget;
        }
        self.collects_left = collects;
    }

    fn free_count(&self) -> usize {
        (1..=self.objects)
            .filter(|&o| self.heap[usize::from(o)].is_none())
            .count()
    }

    fn closure(&self, mut set: Set) -> Set {
        loop {
            let mut next = set;
            for o in members(set) {
                for v in self.heap[usize::from(o)].into_iter().flatten() {
                    if v != 0 {
                        next |= bit(v);
                    }
                }
            }
            if next == set {
                return set;
            }
            set = next;
        }
    }

    pub fn requests(&self, app: usize) -> Vec<Request> {
        let thread = &self.apps[app];
        if thread.flight.is_some() || thread.budget == 0 {
            return Vec::new();
        }
        let room = thread.holds.count_ones() < 6;
        let claimed = self
            .apps
            .iter()
            .filter_map(|a| a.flight.as_ref())
            .filter(|f| f.op == "take" || (f.request == Request::New && f.seen == 0))
            .count();
        let mut all = vec![Request::Rest];
        if room && self.free_count() > claimed {
            all.push(Request::New);
        }
        for o in members(thread.holds) {
            if o != 1 {
                all.push(Request::Drop(o));
            }
            for f in 0..2 {
                let value = self.heap[usize::from(o)].map_or(0, |h| h[usize::from(f)]);
                if room || value == 0 || thread.holds & bit(value) != 0 {
                    all.push(Request::Read(o, f));
                }
                all.push(Request::Write(o, f, 0));
                all.extend(members(thread.holds).map(|v| Request::Write(o, f, v)));
            }
        }
        all
    }

    pub fn can_collect(&self) -> bool {
        self.collect.is_none() && self.collects_left > 0
    }

    pub fn acts(&self) -> Vec<Act> {
        let mut acts = Vec::new();
        for (i, app) in self.apps.iter().enumerate() {
            match &app.flight {
                Some(f) if f.op == "take" => {
                    acts.extend((0..self.free_count()).map(|k| Act::Step(i, k as u8)));
                }
                Some(_) => acts.push(Act::Step(i, 0)),
                None => acts.extend(self.requests(i).into_iter().map(|r| Act::Start(i, r))),
            }
        }
        if self.collect.is_some() {
            acts.push(Act::Collector);
        } else if self.can_collect() {
            acts.push(Act::Collect);
        }
        acts
    }

    pub fn turn(&mut self, thread: usize, choice: u16) -> Result<(), Violation> {
        let act = if thread >= self.apps.len() {
            if self.collect.is_some() {
                Act::Collector
            } else if self.can_collect() {
                Act::Collect
            } else {
                return Ok(());
            }
        } else if self.apps[thread].flight.is_some() {
            Act::Step(thread, (choice % 251) as u8)
        } else {
            let all = self.requests(thread);
            if all.is_empty() {
                return Ok(());
            }
            let wanted: Vec<Request> = match choice % 8 {
                0 | 1 => all.iter().copied().filter(|r| *r == Request::New).collect(),
                2 => all
                    .iter()
                    .copied()
                    .filter(|r| matches!(r, Request::Drop(_)))
                    .collect(),
                3 | 4 => all
                    .iter()
                    .copied()
                    .filter(|r| matches!(r, Request::Read(..)))
                    .collect(),
                5 | 6 => all
                    .iter()
                    .copied()
                    .filter(|r| matches!(r, Request::Write(..)))
                    .collect(),
                _ => Vec::new(),
            };
            let pool = if wanted.is_empty() { &all } else { &wanted };
            Act::Start(thread, pool[usize::from(choice / 8) % pool.len()])
        };
        self.apply(act)
    }

    pub fn idle(&self) -> bool {
        self.collect.is_none() && self.apps.iter().all(|a| a.flight.is_none())
    }

    pub fn collector_busy(&self) -> bool {
        self.collect.is_some()
    }

    pub fn apply(&mut self, act: Act) -> Result<(), Violation> {
        match act {
            Act::Start(i, request) => self.start(i, request),
            Act::Step(i, pick) => self.step_app(i, pick),
            Act::Collect => self.start_collect(),
            Act::Collector => self.step_collector(),
        }
    }

    fn start(&mut self, i: usize, request: Request) -> Result<(), Violation> {
        let mut seen = 0;
        let mut values = 0;
        match request {
            Request::Read(o, f) => {
                seen |= bit(o);
                values |= bit(self.heap[usize::from(o)].map_or(0, |h| h[usize::from(f)]));
            }
            Request::Write(o, _, v) => seen |= bit(o) | if v == 0 { 0 } else { bit(v) },
            Request::Drop(o) => {
                seen |= bit(o);
                self.apps[i].holds &= !bit(o);
            }
            Request::New | Request::Rest => {}
        }
        let app = &mut self.apps[i];
        app.budget -= 1;
        let op = app.machine.answer(&request.line());
        app.flight = Some(Flight {
            request,
            op,
            steps: 0,
            seen,
            poisoned: 0,
            values,
            puts: 0,
        });
        self.finish_app(i)
    }

    fn finish_app(&mut self, i: usize) -> Result<(), Violation> {
        let Some(flight) = &self.apps[i].flight else {
            return Ok(());
        };
        if !flight.op.starts_with("done") {
            return Ok(());
        }
        let value = numbers(&flight.op).first().copied().unwrap_or(0) as u8;
        match flight.request {
            Request::Read(..) | Request::New => {
                if let Request::Read(..) = flight.request {
                    ensure(
                        flight.values & bit(value) != 0,
                        Rule::R3,
                        "read value was never there",
                    )?;
                } else {
                    ensure(value != 0, Rule::R1, "new gave nothing")?;
                }
                if value != 0 {
                    ensure(
                        flight.poisoned & bit(value) == 0,
                        Rule::R1,
                        "answer was freed",
                    )?;
                    ensure(
                        self.heap[usize::from(value)].is_some(),
                        Rule::R1,
                        "answer is free",
                    )?;
                    self.apps[i].holds |= bit(value);
                }
            }
            Request::Write(..) => ensure(flight.puts == 1, Rule::R3, "write did not put once")?,
            Request::Drop(_) | Request::Rest => {}
        }
        self.apps[i].flight = None;
        Ok(())
    }

    fn set_field(&mut self, o: u8, f: u8, v: u8) {
        if let Some(fields) = &mut self.heap[usize::from(o)] {
            fields[usize::from(f)] = v;
        }
        for flight in self.apps.iter_mut().filter_map(|a| a.flight.as_mut()) {
            if flight.request == Request::Read(o, f) {
                flight.values |= bit(v);
            }
        }
    }

    fn word(&mut self, op: &str, n: &[u32]) -> Option<String> {
        let kind = op.split(' ').next()?;
        let w = *n.first()? as usize;
        match kind {
            "load" => Some(self.words[w].to_string()),
            "store" => {
                self.words[w] = n[1];
                Some("ok".into())
            }
            "cas" => {
                let seen = self.words[w];
                if seen == n[1] {
                    self.words[w] = n[2];
                }
                Some(seen.to_string())
            }
            "add" => {
                let seen = self.words[w];
                self.words[w] = seen.wrapping_add(n[1]);
                Some(seen.to_string())
            }
            _ => None,
        }
    }

    fn step_app(&mut self, i: usize, pick: u8) -> Result<(), Violation> {
        let Some(flight) = self.apps[i].flight.as_mut() else {
            return Ok(());
        };
        flight.steps += 1;
        ensure(flight.steps <= 40, Rule::R4, "request took over 40 steps")?;
        let mut op = flight.op.clone();
        let request = flight.request;
        let n = numbers(&op);
        if self.mutant == Mutant::AppWaits
            && op == format!("load {}", Word::Epoch.index())
            && self.collect.is_some()
        {
            return Ok(());
        }
        let is_store = op.starts_with("store ");
        if self.mutant == Mutant::HiddenRoots && is_store && word_of(Word::Held, n[0]) {
            op = format!("store {} 0", n[0]);
        }
        if self.mutant == Mutant::Unregistered && is_store && n[0] > Word::Epoch.index() + 31 {
            op = format!("store {} 0", n[0]);
        }
        let n = numbers(&op);
        let reply = if let Some(reply) = self.word(&op, &n) {
            reply
        } else if op.starts_with("get ") {
            let o = n[0] as u8;
            let v = self.heap[usize::from(o)].map_or(0, |h| h[n[1] as usize]);
            if let Some(flight) = self.apps[i].flight.as_mut() {
                if v != 0 {
                    flight.seen |= bit(v);
                }
            }
            v.to_string()
        } else if op.starts_with("put ") {
            let (o, f, mut v) = (n[0] as u8, n[1] as u8, n[2] as u8);
            ensure(
                request == Request::Write(o, f, v),
                Rule::R3,
                "put without that write",
            )?;
            if self.mutant == Mutant::WrongPut {
                v = 0;
            }
            ensure(
                request == Request::Write(o, f, v),
                Rule::R3,
                "wrong value written",
            )?;
            let times = if self.mutant == Mutant::DoublePut {
                2
            } else {
                1
            };
            for _ in 0..times {
                self.set_field(o, f, v);
                if let Some(flight) = self.apps[i].flight.as_mut() {
                    flight.puts += 1;
                }
            }
            "ok".into()
        } else if op == "take" {
            let free: Vec<u8> = (1..=self.objects)
                .filter(|&o| self.heap[usize::from(o)].is_none())
                .collect();
            ensure(!free.is_empty(), Rule::R2, "heap exhausted")?;
            let o = free[usize::from(pick) % free.len()];
            self.heap[usize::from(o)] = Some([0, 0]);
            if let Some(flight) = self.apps[i].flight.as_mut() {
                flight.seen |= bit(o);
            }
            o.to_string()
        } else {
            return ensure(false, Rule::R3, "app used a forbidden operation");
        };
        let app = &mut self.apps[i];
        let next = app.machine.answer(&reply);
        if let Some(flight) = app.flight.as_mut() {
            flight.op = next;
        }
        self.finish_app(i)
    }

    fn start_collect(&mut self) -> Result<(), Violation> {
        self.collects_left -= 1;
        let mut roots = 0;
        for app in &self.apps {
            roots |= app.holds | app.flight.as_ref().map_or(0, |f| f.seen);
        }
        let kept = self.closure(roots);
        self.fresh = (1..=self.objects)
            .filter(|&o| self.heap[usize::from(o)].is_some() && kept & bit(o) == 0)
            .fold(0, |set, o| set | bit(o));
        let op = self.collector.answer("collect");
        self.collect = Some(Collect {
            op,
            steps: 0,
            quiet: 0,
        });
        self.finish_collect()
    }

    fn finish_collect(&mut self) -> Result<(), Violation> {
        if self.collect.as_ref().is_some_and(|c| c.op == "done") {
            ensure(self.due == 0, Rule::R2, "old garbage survived")?;
            self.due = self.fresh;
            self.fresh = 0;
            self.collect = None;
        }
        Ok(())
    }

    fn free(&mut self, o: u8) -> Result<(), Violation> {
        ensure(
            self.heap[usize::from(o)].is_some(),
            Rule::R1,
            "freed a free object",
        )?;
        let roots = self.apps.iter().fold(0, |set, a| set | a.holds);
        ensure(
            self.closure(roots) & bit(o) == 0,
            Rule::R1,
            "freed a live object",
        )?;
        for f in 0..2 {
            self.set_field(o, f, 0);
        }
        self.heap[usize::from(o)] = None;
        self.freed += 1;
        self.due &= !bit(o);
        self.fresh &= !bit(o);
        for flight in self.apps.iter_mut().filter_map(|a| a.flight.as_mut()) {
            flight.poisoned |= flight.seen & bit(o);
        }
        Ok(())
    }

    fn step_collector(&mut self) -> Result<(), Violation> {
        let fair = self.fair;
        let Some(collect) = self.collect.as_mut() else {
            return Ok(());
        };
        let op = collect.op.clone();
        let yields = op == "pause" && self.mutant != Mutant::BusyWait;
        if fair {
            collect.steps += 1;
            collect.quiet = if yields { 0 } else { collect.quiet + 1 };
            ensure(collect.steps <= 4000, Rule::R5, "over 4000 steps")?;
            ensure(
                collect.quiet <= 1500,
                Rule::R5,
                "over 1500 steps without pause",
            )?;
        }
        let n = numbers(&op);
        let reply = if let Some(mut reply) = self.word(&op, &n) {
            let load = op.starts_with("load ");
            match self.mutant {
                Mutant::NoShades if load && word_of(Word::Tag, n[0]) => reply = "0".into(),
                Mutant::NoGrace if load && word_of(Word::Seq, n[0]) => reply = "0".into(),
                Mutant::CollectorStuck | Mutant::BusyWait if load && word_of(Word::Seq, n[0]) => {
                    reply = "1".into();
                }
                _ => {}
            }
            reply
        } else if op.starts_with("get ") {
            self.heap[n[0] as usize]
                .map_or(0, |h| h[n[1] as usize])
                .to_string()
        } else if op.starts_with("free ") {
            if self.mutant != Mutant::NeverFree {
                self.free(n[0] as u8)?;
            }
            "ok".into()
        } else if op == "pause" {
            "ok".into()
        } else {
            return ensure(false, Rule::R3, "collector changed the heap");
        };
        let next = self.collector.answer(&reply);
        if let Some(collect) = self.collect.as_mut() {
            collect.op = next;
        }
        self.finish_collect()
    }
}
