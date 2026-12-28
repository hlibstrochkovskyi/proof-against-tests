use proptest::prelude::*;
use solution::Machine;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Request {
    Rest,
    Drop(usize),
    Read(usize, usize),
    Write(usize, usize, usize),
    New,
    Collect,
}

impl Request {
    fn line(self) -> String {
        match self {
            Self::Rest => "rest".into(),
            Self::Drop(o) => format!("drop {o}"),
            Self::Read(o, f) => format!("read {o} {f}"),
            Self::Write(o, f, v) => format!("write {o} {f} {v}"),
            Self::New => "new".into(),
            Self::Collect => "collect".into(),
        }
    }
}

#[derive(Default)]
struct Thread {
    code: Machine,
    roots: usize,
    active: Option<Request>,
    output: String,
    steps: usize,
    uninterrupted: usize,
    seen: usize,
    possible: usize,
    writes: usize,
    stale: usize,
}

struct World {
    threads: Vec<Thread>,
    heap: Vec<Option<[usize; 2]>>,
    words: [u32; 128],
    due: usize,
    next: usize,
}

impl World {
    fn new(apps: usize, n: usize) -> Self {
        let threads = (0..=apps)
            .map(|i| {
                let mut t = Thread::default();
                let init = if i == 0 {
                    format!("collector {apps} {n}")
                } else {
                    t.roots = 2;
                    format!("app {i} {apps} {n}")
                };
                assert_eq!(t.code.answer(&init), "done");
                t
            })
            .collect();
        let mut heap = vec![None; n + 1];
        heap[1] = Some([0; 2]);
        Self {
            threads,
            heap,
            words: [0; 128],
            due: 0,
            next: 0,
        }
    }

    fn reachable(&self, pending: bool) -> usize {
        let mut live = self.threads.iter().skip(1).fold(0, |mask, t| {
            mask | t.roots | if pending { t.seen } else { 0 }
        });
        loop {
            let old = live;
            for (o, fields) in self.heap.iter().enumerate().skip(1) {
                if live & (1 << o) != 0 {
                    for v in fields.expect("R1 reachable free object") {
                        live |= 1 << v;
                    }
                }
            }
            if live == old {
                return live;
            }
        }
    }

    fn available(&self) -> Vec<usize> {
        (1..self.heap.len())
            .filter(|&o| self.heap[o].is_none())
            .collect()
    }

    fn start(&mut self, i: usize, r: Request) {
        if r == Request::Collect {
            self.due = self.next;
            self.next = 0;
            let protected = self.reachable(true);
            for o in 1..self.heap.len() {
                if self.heap[o].is_some() && protected & (1 << o) == 0 {
                    self.next |= 1 << o;
                }
            }
        }
        let t = &mut self.threads[i];
        assert!(t.active.is_none());
        t.active = Some(r);
        t.output = t.code.answer(&r.line());
        t.steps = 0;
        t.uninterrupted = 0;
        t.writes = 0;
        t.stale = 0;
        t.possible = if let Request::Read(o, f) = r {
            1 << self.heap[o].unwrap()[f]
        } else {
            0
        };
    }

    fn finish(&mut self, i: usize, value: Option<usize>) {
        let t = &mut self.threads[i];
        match t.active.take().unwrap() {
            Request::Read(..) | Request::New => {
                let v = value.unwrap();
                assert_eq!(t.stale & (1 << v), 0, "R1 stale result");
                assert_ne!(t.possible & (1 << v), 0, "R3 invalid result");
                if v != 0 {
                    assert!(self.heap[v].is_some(), "R1 free result");
                    t.roots |= 1 << v;
                }
            }
            Request::Write(..) => assert_eq!(t.writes, 1, "R3 write count"),
            Request::Drop(o) => t.roots &= !(1 << o),
            Request::Rest => (),
            Request::Collect => assert_eq!(self.due, 0, "R2 overdue garbage"),
        }
        t.seen = 0;
    }

    fn step(&mut self, thread_id: usize, choice: usize) {
        let t = &mut self.threads[thread_id];
        t.steps += 1;
        t.uninterrupted += 1;
        if thread_id == 0 {
            assert!(
                t.steps <= 4000 && t.uninterrupted <= 1500,
                "R5 collector budget"
            );
        } else {
            assert!(t.steps <= 40, "R4 app budget");
        }
        let mut parts = t.output.split_whitespace();
        let op = parts.next().unwrap();
        let args: Vec<usize> = parts.map(|s| s.parse().unwrap()).collect();
        let response = match (op, args.as_slice()) {
            ("done", [] | [_]) => return self.finish(thread_id, args.first().copied()),
            ("load", [w]) => self.words[*w].to_string(),
            ("store", [w, v]) => {
                self.words[*w] = u32::try_from(*v).unwrap();
                "ok".into()
            }
            ("pause", []) => {
                assert_eq!(thread_id, 0);
                t.uninterrupted = 0;
                "ok".into()
            }
            ("get", [o, f]) => {
                let v = self.heap[*o].unwrap()[*f];
                if thread_id != 0 {
                    assert_eq!(t.active, Some(Request::Read(*o, *f)));
                    t.seen |= 1 << v;
                }
                v.to_string()
            }
            ("put", [o, f, v]) => {
                assert_eq!(t.active, Some(Request::Write(*o, *f, *v)), "R3 wrong write");
                t.writes += 1;
                self.heap[*o].as_mut().unwrap()[*f] = *v;
                for other in &mut self.threads {
                    if other.active == Some(Request::Read(*o, *f)) {
                        other.possible |= 1 << v;
                    }
                }
                "ok".into()
            }
            ("take", []) => {
                assert_eq!(t.active, Some(Request::New));
                assert_eq!(t.seen, 0);
                let free = self.available();
                let o = free[choice % free.len()];
                self.heap[o] = Some([0; 2]);
                self.threads[thread_id].seen = 1 << o;
                self.threads[thread_id].possible = 1 << o;
                o.to_string()
            }
            ("free", [o]) => {
                assert_eq!(thread_id, 0);
                let bit = 1 << o;
                assert_eq!(self.reachable(false) & bit, 0, "R1 live free");
                assert!(self.heap[*o].take().is_some(), "R1 double free");
                self.due &= !bit;
                self.next &= !bit;
                for other in &mut self.threads {
                    other.stale |= other.seen & bit;
                }
                "ok".into()
            }
            _ => panic!("bad output {}", t.output),
        };
        let t = &mut self.threads[thread_id];
        t.output = t.code.answer(&response);
    }

    fn run(&mut self, thread_id: usize, r: Request) {
        self.start(thread_id, r);
        while self.threads[thread_id].active.is_some() {
            self.step(thread_id, 0);
        }
    }

    fn turn(&mut self, thread_id: usize, seed: usize) {
        if self.threads[thread_id].active.is_none() {
            if thread_id == 0 {
                self.start(0, Request::Collect);
            } else {
                let roots = self.threads[thread_id].roots;
                let held: Vec<_> = (1..self.heap.len())
                    .filter(|o| roots & (1 << o) != 0)
                    .collect();
                let o = held[(seed / 16) % held.len()];
                let v = held[(seed / 256) % held.len()];
                let f = (seed / 8) % 2;
                let r = match seed % 8 {
                    0 | 1
                        if held.len() < 6
                            && self.available().len()
                                > self
                                    .threads
                                    .iter()
                                    .filter(|t| t.active == Some(Request::New) && t.seen == 0)
                                    .count() =>
                    {
                        Request::New
                    }
                    2 | 3 if held.len() > 1 => {
                        Request::Drop(held[1 + (seed / 16) % (held.len() - 1)])
                    }
                    4 if held.len() < 6 => Request::Read(o, f),
                    5 | 6 => Request::Write(o, f, v),
                    7 => Request::Write(o, f, 0),
                    _ => Request::Rest,
                };
                self.start(thread_id, r);
            }
        } else {
            self.step(thread_id, seed);
        }
    }

    fn drain(&mut self) {
        for _ in 0..3 {
            if self.threads[0].active.is_none() {
                self.start(0, Request::Collect);
            }
            while self.threads[0].active.is_some() {
                let paused = self.threads[0].output == "pause";
                self.step(0, 0);
                if paused {
                    for i in 1..self.threads.len() {
                        if self.threads[i].active.is_none() {
                            self.start(i, Request::Rest);
                        } else {
                            self.step(i, 0);
                        }
                    }
                }
            }
        }
        for i in 1..self.threads.len() {
            while self.threads[i].active.is_some() {
                self.step(i, 0);
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]
    #[test]
    fn interleavings(apps in 1..=4usize,n in 4..=16usize,schedule in prop::collection::vec((any::<u8>(),any::<u16>(),1..10usize),1..250)){
        let mut w=World::new(apps,n);
        for (id,x,count) in schedule {
            let i=usize::from(id)%(apps+1);
            for k in 0..count {w.turn(i,usize::from(x)+k);}
        }
        w.drain();
    }
}

#[test]
fn deleted_edge_during_read() {
    let mut w = World::new(2, 4);
    w.run(1, Request::New);
    w.run(1, Request::Write(1, 0, 2));
    w.run(1, Request::Write(2, 1, 2));
    w.run(1, Request::Drop(2));
    w.start(2, Request::Read(1, 0));
    w.step(2, 0);
    w.run(1, Request::Write(1, 0, 0));
    w.drain();
    w.run(2, Request::Drop(2));
    w.drain();
    w.run(1, Request::New);
    assert_eq!(w.heap[2], Some([0; 2]));
}

#[test]
#[should_panic(expected = "R1 live free")]
fn free_root() {
    let mut w = World::new(1, 4);
    w.start(0, Request::Collect);
    w.threads[0].output = "free 1".into();
    w.step(0, 0);
}
#[test]
#[should_panic(expected = "R2 overdue")]
fn skip_sweeps() {
    let mut w = World::new(1, 4);
    w.run(1, Request::New);
    w.run(1, Request::Drop(2));
    w.words[10] = 0;
    w.drain();
}
#[test]
#[should_panic(expected = "R3 write count")]
fn omit_write() {
    let mut w = World::new(1, 4);
    w.start(1, Request::Write(1, 1, 1));
    w.threads[1].output = "done".into();
    w.step(1, 0);
}
#[test]
#[should_panic(expected = "R4 app budget")]
fn spinning_app() {
    let mut w = World::new(1, 4);
    w.start(1, Request::Rest);
    loop {
        w.threads[1].output = "load 0".into();
        w.step(1, 0);
    }
}
#[test]
#[should_panic(expected = "R5 collector budget")]
fn spinning_collector() {
    let mut w = World::new(1, 4);
    w.start(0, Request::Collect);
    loop {
        w.threads[0].output = "pause".into();
        w.step(0, 0);
    }
}

#[test]
fn busy_apps_across_epoch_wrap() {
    let mut world = World::new(4, 16);
    for epoch in 0..2050 {
        world.start(0, Request::Collect);
        let mut tick = epoch;
        while world.threads[0].active.is_some() {
            for app in 1..=4 {
                world.turn(app, tick * 37 + app);
            }
            world.step(0, 0);
            tick += 1;
        }
    }
    world.drain();
}

#[test]
#[should_panic(expected = "R5 collector budget")]
fn missing_pause() {
    let mut world = World::new(1, 4);
    world.start(0, Request::Collect);
    loop {
        world.threads[0].output = "load 1".into();
        world.step(0, 0);
    }
}
