#![cfg(test)]
use proptest::prelude::*;
use solution::Machine;
use std::collections::BTreeSet;

type Set = BTreeSet<usize>;

#[derive(Debug, Clone, Copy)]
enum Request {
    Read(usize, usize),
    Write(usize, usize, usize),
    New,
    Drop(usize),
    Rest,
    Collect,
}

impl Request {
    fn line(self) -> String {
        match self {
            Self::Read(o, f) => format!("read {o} {f}"),
            Self::Write(o, f, v) => format!("write {o} {f} {v}"),
            Self::New => "new".into(),
            Self::Drop(o) => format!("drop {o}"),
            Self::Rest => "rest".into(),
            Self::Collect => "collect".into(),
        }
    }
}

struct Pending {
    request: Request,
    input: String,
    steps: usize,
    uninterrupted: usize,
    possible: Set,
    seen: Option<(usize, usize)>,
    writes: usize,
}

struct Thread {
    code: Machine,
    held: Set,
    pending: Option<Pending>,
}

struct World {
    threads: Vec<Thread>,
    words: [u32; 128],
    fields: Vec<[usize; 2]>,
    free: Set,
    generations: Vec<usize>,
    due: Set,
    recent: Set,
    completed: usize,
}

#[derive(Debug, PartialEq, Eq)]
enum Failure {
    UnsafeFree,
    StaleResult,
    Late,
    BadRead,
    BadWrite,
    SlowApp,
    SlowCollection,
    MissingPause,
}

type Check = Result<(), Failure>;

impl World {
    fn new(apps: usize, n: usize, base: usize) -> Self {
        let threads = (0..=apps)
            .map(|i| {
                let mut code = Machine::new();
                let init = if i == 0 {
                    format!("collector {apps} {n}")
                } else {
                    format!("app {} {apps} {n}", i - 1 + base)
                };
                assert_eq!(code.answer(&init), "done");
                Thread {
                    code,
                    held: Set::from([1]),
                    pending: None,
                }
            })
            .collect();
        Self {
            threads,
            words: [0; 128],
            fields: vec![[0; 2]; n + 1],
            free: (2..=n).collect(),
            generations: vec![0; n + 1],
            due: Set::new(),
            recent: Set::new(),
            completed: 0,
        }
    }

    fn reachable(&self, include_pending: bool) -> Set {
        let mut work = vec![];
        for t in &self.threads {
            work.extend(t.held.iter().copied());
            if include_pending && let Some((o, _)) = t.pending.as_ref().and_then(|p| p.seen) {
                work.push(o);
            }
        }
        let mut reached = Set::new();
        while let Some(o) = work.pop() {
            if o != 0 && reached.insert(o) {
                work.extend(self.fields[o]);
            }
        }
        reached
    }

    fn begin(&mut self, i: usize, request: Request) {
        assert!(self.threads[i].pending.is_none());
        let mut possible = Set::new();
        match request {
            Request::Collect => {
                let protected = self.reachable(true);
                self.due = std::mem::take(&mut self.recent);
                self.recent = (1..self.fields.len())
                    .filter(|o| !self.free.contains(o) && !protected.contains(o))
                    .collect();
            }
            Request::Drop(o) => {
                self.threads[i].held.remove(&o);
            }
            Request::Read(o, f) => {
                possible.insert(self.fields[o][f]);
            }
            Request::New | Request::Rest | Request::Write(..) => {}
        }
        self.threads[i].pending = Some(Pending {
            request,
            input: request.line(),
            steps: 0,
            uninterrupted: 0,
            possible,
            seen: None,
            writes: 0,
        });
    }

    fn finish(&mut self, i: usize, p: &Pending, value: Option<usize>) -> Check {
        match p.request {
            Request::Collect => {
                if !self.due.is_empty() {
                    return Err(Failure::Late);
                }
                self.completed += 1;
            }
            Request::Read(..) | Request::New => {
                let o = value.unwrap();
                if matches!(p.request, Request::Read(..)) && !p.possible.contains(&o) {
                    return Err(Failure::BadRead);
                }
                if p.seen != Some((o, self.generations[o]))
                    || self.free.contains(&o)
                    || (o == 0 && matches!(p.request, Request::New))
                {
                    return Err(Failure::StaleResult);
                }
                if o != 0 {
                    self.threads[i].held.insert(o);
                    assert!(self.threads[i].held.len() <= 6);
                }
                return Ok(());
            }
            Request::Write(..) => {
                if p.writes != 1 {
                    return Err(Failure::BadWrite);
                }
            }
            Request::Drop(_) | Request::Rest => {}
        }
        assert_eq!(value, None);
        Ok(())
    }

    fn step(&mut self, i: usize, choice: usize) -> Check {
        self.inject(i, choice, None)
    }

    fn inject(&mut self, actor: usize, choice: usize, mutation: Option<&str>) -> Check {
        let thread = &mut self.threads[actor];
        let mut call = thread.pending.take().unwrap();
        let actual = thread.code.answer(&call.input);
        let mut tokens = mutation.unwrap_or(&actual).split_whitespace();
        let op = tokens.next().unwrap();
        let mut arg = || tokens.next().unwrap().parse::<usize>().unwrap();
        call.steps += 1;
        call.uninterrupted += 1;
        if actor != 0 && call.steps > 40 {
            return Err(Failure::SlowApp);
        }
        if actor == 0 && call.steps > 4000 {
            return Err(Failure::SlowCollection);
        }
        if op == "pause" {
            call.uninterrupted = 0;
        }
        if actor == 0 && call.uninterrupted > 1500 {
            return Err(Failure::MissingPause);
        }
        call.input = match op {
            "done" => return self.finish(actor, &call, tokens.next().map(|s| s.parse().unwrap())),
            "load" => self.words[arg()].to_string(),
            "store" => {
                let word = arg();
                self.words[word] = tokens.next().unwrap().parse().unwrap();
                "ok".into()
            }
            "pause" => {
                assert_eq!(actor, 0);
                "ok".into()
            }
            "take" => {
                assert!(matches!(call.request, Request::New) && call.seen.is_none());
                let object = *self.free.iter().nth(choice % self.free.len()).unwrap();
                self.free.remove(&object);
                assert_eq!(self.fields[object], [0; 2]);
                call.seen = Some((object, self.generations[object]));
                object.to_string()
            }
            "get" => {
                let (object, field) = (arg(), arg());
                assert!(!self.free.contains(&object));
                let value = self.fields[object][field];
                if actor != 0 {
                    call.seen = Some((value, self.generations[value]));
                }
                value.to_string()
            }
            "put" => {
                let (object, field, value) = (arg(), arg(), arg());
                if !matches!(call.request,Request::Write(a,b,c) if (a,b,c)==(object,field,value))
                    || call.writes != 0
                {
                    return Err(Failure::BadWrite);
                }
                call.writes += 1;
                self.fields[object][field] = value;
                for pending in self
                    .threads
                    .iter_mut()
                    .filter_map(|thread| thread.pending.as_mut())
                {
                    if matches!(pending.request,Request::Read(a,b) if (a,b)==(object,field)) {
                        pending.possible.insert(value);
                    }
                }
                "ok".into()
            }
            "free" => {
                assert_eq!(actor, 0);
                let object = arg();
                if self.reachable(false).contains(&object) || !self.free.insert(object) {
                    return Err(Failure::UnsafeFree);
                }
                self.fields[object] = [0; 2];
                self.generations[object] += 1;
                self.due.remove(&object);
                self.recent.remove(&object);
                "ok".into()
            }
            _ => panic!("unexpected operation {actual}"),
        };
        assert_eq!(tokens.next(), None);
        self.threads[actor].pending = Some(call);
        Ok(())
    }

    fn schedule(&mut self, i: usize, action: u8, x: usize, y: usize) -> Check {
        if self.threads[i].pending.is_none() {
            let held = &self.threads[i].held;
            let at = |k: usize| *held.iter().nth(k % held.len()).unwrap();
            let reserved = self
                .threads
                .iter()
                .filter_map(|t| t.pending.as_ref())
                .filter(|p| matches!(p.request, Request::New) && p.seen.is_none())
                .count();
            let request = if i == 0 {
                Request::Collect
            } else {
                match action % 10 {
                    0..=2 if held.len() < 6 && self.free.len() > reserved => Request::New,
                    3 | 4 if held.len() < 6 => Request::Read(at(x), y % 2),
                    5..=7 => Request::Write(at(x), y % 2, if y % 8 < 2 { 0 } else { at(y / 2) }),
                    _ if held.len() > 1 => Request::Drop(at(1 + x % (held.len() - 1))),
                    _ => Request::Rest,
                }
            };
            self.begin(i, request);
        }
        self.step(i, y)
    }

    fn run(&mut self, i: usize, request: Request) -> Check {
        self.begin(i, request);
        while self.threads[i].pending.is_some() {
            self.step(i, 0)?;
        }
        Ok(())
    }

    fn drain(&mut self) -> Check {
        let target = self.completed + 3;
        while self.completed < target {
            for i in 1..self.threads.len() {
                if self.threads[i].pending.is_none() {
                    self.begin(i, Request::Rest);
                }
                self.step(i, 0)?;
            }
            self.schedule(0, 0, 0, 0)?;
        }
        Ok(())
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]
    #[test]
    fn interleavings(apps in 1usize..=4,n in 4usize..=16,base in 0usize..=1,
        schedule in prop::collection::vec((any::<u8>(),any::<u8>(),any::<u8>(),any::<u8>(),1u8..=12),1..180)){
        let mut w=World::new(apps,n,base);
        for (who,a,x,y,count) in schedule {
            for k in 0..count {
                let i=usize::from(who)%(apps+1);
                prop_assert_eq!(w.schedule(i,a,usize::from(x),usize::from(y)+usize::from(k)),Ok(()));
            }
        }
        prop_assert_eq!(w.drain(),Ok(()));
    }

    #[test]
    fn busy_rounds(apps in 1usize..=4,n in 4usize..=16,
        rounds in prop::collection::vec((any::<u8>(),any::<u8>(),any::<u8>(),any::<u8>()),10..160)){
        let mut w=World::new(apps,n,0);
        for (shift,a,x,y) in rounds {
            for j in 0..=apps {
                let i=(j+usize::from(shift))%(apps+1);
                prop_assert_eq!(w.schedule(i,a.wrapping_add(u8::try_from(i).unwrap()),usize::from(x),usize::from(y)),Ok(()));
            }
        }
        prop_assert_eq!(w.drain(),Ok(()));
    }
}

fn delayed_reader() -> World {
    let mut w = World::new(2, 4, 1);
    w.run(1, Request::New).unwrap();
    w.run(1, Request::Write(1, 0, 2)).unwrap();
    w.run(1, Request::Drop(2)).unwrap();
    w.begin(2, Request::Read(1, 0));
    w.step(2, 0).unwrap();
    w.run(1, Request::Write(1, 0, 0)).unwrap();
    w.begin(0, Request::Collect);
    w
}

#[test]
fn pending_read_survives_unlink_and_long_stall() {
    let mut w = delayed_reader();
    for _ in 0..1700 {
        w.step(0, 0).unwrap();
    }
    w.drain().unwrap();
    assert!(w.threads[2].held.contains(&2));
    w.run(2, Request::Drop(2)).unwrap();
    w.drain().unwrap();
    assert!(w.free.contains(&2));
}

#[test]
fn r1_catches_live_double_and_recycled_frees() {
    let mut w = World::new(1, 4, 0);
    w.begin(0, Request::Collect);
    assert_eq!(w.inject(0, 0, Some("free 1")), Err(Failure::UnsafeFree));
    w.begin(0, Request::Collect);
    assert_eq!(w.inject(0, 0, Some("free 2")), Err(Failure::UnsafeFree));
    let mut w = delayed_reader();
    w.inject(0, 0, Some("free 2")).unwrap();
    w.run(1, Request::New).unwrap();
    w.step(2, 0).unwrap();
    assert_eq!(w.step(2, 0), Err(Failure::StaleResult));
}

#[test]
fn r2_catches_skipped_sweeps() {
    let mut w = World::new(1, 4, 0);
    w.run(1, Request::New).unwrap();
    w.run(1, Request::Drop(2)).unwrap();
    w.begin(0, Request::Collect);
    w.inject(0, 0, Some("done")).unwrap();
    w.begin(0, Request::Collect);
    assert_eq!(w.inject(0, 0, Some("done")), Err(Failure::Late));
}

#[test]
fn r3_catches_fabricated_read_missing_and_duplicate_write() {
    let mut w = World::new(1, 4, 0);
    w.begin(1, Request::Read(1, 0));
    assert_eq!(w.inject(1, 0, Some("done 1")), Err(Failure::BadRead));
    let mut w = World::new(1, 4, 0);
    w.begin(1, Request::Write(1, 0, 1));
    assert_eq!(w.inject(1, 0, Some("done")), Err(Failure::BadWrite));
    let mut w = World::new(1, 4, 0);
    w.begin(1, Request::Write(1, 0, 1));
    w.step(1, 0).unwrap();
    assert_eq!(w.inject(1, 0, Some("put 1 0 1")), Err(Failure::BadWrite));
}

#[test]
fn r4_catches_spinning_app() {
    let mut w = World::new(1, 4, 0);
    w.begin(1, Request::Rest);
    for _ in 0..40 {
        w.inject(1, 0, Some("load 0")).unwrap();
    }
    assert_eq!(w.inject(1, 0, Some("load 0")), Err(Failure::SlowApp));
}

#[test]
fn r5_catches_spinning_and_endlessly_pausing() {
    for (op, limit, failure) in [
        ("load 0", 1500, Failure::MissingPause),
        ("pause", 4000, Failure::SlowCollection),
    ] {
        let mut w = World::new(1, 4, 0);
        w.begin(0, Request::Collect);
        for _ in 0..limit {
            w.run(1, Request::Rest).unwrap();
            w.inject(0, 0, Some(op)).unwrap();
        }
        assert_eq!(w.inject(0, 0, Some(op)), Err(failure));
    }
}

#[test]
fn full_heap_cycle_is_traced_then_reclaimed() {
    let mut world = World::new(4, 16, 0);
    for id in 2..=16 {
        world.run(1, Request::New).unwrap();
        world.run(1, Request::Write(id - 1, 0, id)).unwrap();
        world
            .run(1, Request::Write(id, 1, if id == 2 { 2 } else { id - 1 }))
            .unwrap();
        if id > 2 {
            world.run(1, Request::Drop(id - 1)).unwrap();
        }
    }
    world.run(1, Request::Drop(16)).unwrap();
    world.drain().unwrap();
    assert!(world.free.is_empty());
    world.run(1, Request::Write(1, 0, 0)).unwrap();
    world.drain().unwrap();
    assert_eq!(world.free.len(), 15);
}
