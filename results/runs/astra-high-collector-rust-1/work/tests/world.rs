use proptest::prelude::*;
use solution::Machine;
use std::collections::BTreeSet;

type Set = BTreeSet<usize>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Call {
    Rest,
    New,
    Drop(usize),
    Read(usize, usize),
    Write(usize, usize, usize),
    Collect,
}

impl Call {
    fn line(self) -> String {
        match self {
            Self::Rest => "rest".into(),
            Self::New => "new".into(),
            Self::Drop(o) => format!("drop {o}"),
            Self::Read(o, f) => format!("read {o} {f}"),
            Self::Write(o, f, v) => format!("write {o} {f} {v}"),
            Self::Collect => "collect".into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Load(usize),
    Store(usize, u32),
    Cas(usize, u32, u32),
    Add(usize, u32),
    Get(usize, usize),
    Put(usize, usize, usize),
    Swap(usize, usize, usize, usize),
    Take,
    Free(usize),
    Pause,
    Done(Option<usize>),
}

impl Op {
    fn parse(line: &str) -> Self {
        let index = |s: &str| s.parse::<usize>().unwrap();
        let value = |s: &str| s.parse::<u32>().unwrap();
        match line.split(' ').collect::<Vec<_>>().as_slice() {
            ["load", w] => Self::Load(index(w)),
            ["store", w, v] => Self::Store(index(w), value(v)),
            ["cas", w, x, y] => Self::Cas(index(w), value(x), value(y)),
            ["add", w, d] => Self::Add(index(w), value(d)),
            ["get", o, f] => Self::Get(index(o), index(f)),
            ["put", o, f, v] => Self::Put(index(o), index(f), index(v)),
            ["swap", o, f, x, y] => Self::Swap(index(o), index(f), index(x), index(y)),
            ["take"] => Self::Take,
            ["free", o] => Self::Free(index(o)),
            ["pause"] => Self::Pause,
            ["done"] => Self::Done(None),
            ["done", v] => Self::Done(Some(index(v))),
            _ => panic!("invalid output {line:?}"),
        }
    }
}

#[derive(Debug)]
struct Flight {
    call: Call,
    next: Op,
    steps: usize,
    uninterrupted: usize,
    read_values: Set,
    seen: Set,
    freed_since_seen: Set,
    taken: Option<usize>,
    writes: usize,
}

impl Flight {
    fn observe(&mut self, o: usize) -> String {
        if o != 0 {
            self.seen.insert(o);
        }
        o.to_string()
    }

    fn charge(&mut self, op: Op) {
        self.steps += 1;
        if self.call == Call::Collect {
            if op == Op::Pause {
                self.uninterrupted = 0;
            } else {
                self.uninterrupted += 1;
            }
            assert!(self.uninterrupted <= 1500, "R5 missing pause");
            assert!(self.steps <= 4000, "R5 total limit");
        } else {
            assert!(self.steps <= 40, "R4 app limit");
        }
    }

    fn check_answer(&self, result: Option<usize>) {
        if let Some(o) = result {
            assert!(!self.freed_since_seen.contains(&o), "R1 stale answer");
        }
        match self.call {
            Call::Read(..) => {
                assert!(
                    self.read_values.contains(&result.unwrap()),
                    "R3 invented value"
                );
            }
            Call::New => {
                assert!(self.taken.is_some());
                assert_eq!(self.taken, result);
            }
            Call::Write(..) => {
                assert_eq!(self.writes, 1, "R3 missing write");
                assert_eq!(result, None);
            }
            Call::Rest | Call::Drop(_) | Call::Collect => assert_eq!(result, None),
        }
    }
}

#[derive(Debug)]
struct Process {
    machine: Machine,
    running: Option<Flight>,
}

impl Process {
    fn new(line: &str) -> Self {
        let mut machine = Machine::new();
        assert_eq!(machine.answer(line), "done");
        Self {
            machine,
            running: None,
        }
    }

    fn active(&mut self) -> &mut Flight {
        self.running.as_mut().unwrap()
    }
}

#[derive(Debug, Default, Clone, Copy)]
enum Fault {
    #[default]
    None,
    ForgetRoots,
    DoubleFree,
    ReclaimPending,
    Leak,
    Fabricate,
    SkipWrite,
    RepeatWrite,
    MisplaceWrite,
    StrayWrite,
    SpinApp,
    SpinCollector,
    EndlessPauses,
}

impl Fault {
    fn inject(self, call: Call, op: Op) -> Op {
        match (self, call, op) {
            (Self::ForgetRoots, _, Op::Store(w @ 1..=4, v)) if v > 1 => Op::Store(w, 2),
            (Self::DoubleFree, Call::Collect, Op::Done(_))
            | (Self::ReclaimPending, Call::Collect, Op::Store(0, 1)) => Op::Free(2),
            (Self::Leak, _, Op::Free(_)) | (Self::SkipWrite, _, Op::Put(..)) => Op::Store(127, 0),
            (Self::Fabricate, Call::Read(..), Op::Done(_)) => Op::Done(Some(1)),
            (Self::RepeatWrite, Call::Write(o, f, v), Op::Done(_)) => Op::Put(o, f, v),
            (Self::MisplaceWrite, _, Op::Put(o, f, v)) => Op::Put(o, 1 - f, v),
            (Self::StrayWrite, Call::Rest, _) => Op::Put(1, 0, 1),
            (Self::SpinApp, Call::Rest, _) | (Self::SpinCollector, Call::Collect, _) => Op::Load(0),
            (Self::EndlessPauses, Call::Collect, _) => Op::Pause,
            _ => op,
        }
    }
}

struct World {
    processes: Vec<Process>,
    held: Vec<Set>,
    heap: Vec<Option<[usize; 2]>>,
    words: [u32; 128],
    due: Set,
    next_due: Set,
    fault: Fault,
}

impl World {
    fn new(apps: usize, objects: usize, base: usize) -> Self {
        let mut processes = (base..base + apps)
            .map(|i| Process::new(&format!("app {i} {apps} {objects}")))
            .collect::<Vec<_>>();
        processes.push(Process::new(&format!("collector {apps} {objects}")));
        let mut heap = vec![None; objects + 1];
        heap[1] = Some([0; 2]);
        Self {
            processes,
            held: vec![Set::from([1]); apps],
            heap,
            words: [0; 128],
            due: Set::new(),
            next_due: Set::new(),
            fault: Fault::None,
        }
    }

    fn collector(&self) -> usize {
        self.held.len()
    }

    fn reachable(&self, include_pending: bool) -> Set {
        let mut stack: Vec<_> = self.held.iter().flatten().copied().collect();
        if include_pending {
            for process in &self.processes {
                if let Some(request) = &process.running {
                    stack.extend(&request.seen);
                }
            }
        }
        let mut found = Set::new();
        while let Some(o) = stack.pop() {
            if o != 0 && found.insert(o) {
                stack.extend(self.heap[o].expect("R1 reachable free object"));
            }
        }
        found
    }

    fn garbage(&self) -> Set {
        let protected = self.reachable(true);
        (1..self.heap.len())
            .filter(|o| self.heap[*o].is_some() && !protected.contains(o))
            .collect()
    }

    fn available(&self) -> usize {
        let free = self
            .heap
            .iter()
            .skip(1)
            .filter(|slot| slot.is_none())
            .count();
        let promised = self
            .processes
            .iter()
            .filter_map(|p| p.running.as_ref())
            .filter(|r| r.call == Call::New && r.taken.is_none())
            .count();
        free - promised
    }

    fn start(&mut self, id: usize, call: Call) {
        assert!(self.processes[id].running.is_none());
        assert_eq!(call == Call::Collect, id == self.collector());
        let mut read_values = Set::new();
        match call {
            Call::Collect => self.next_due = self.garbage(),
            Call::Drop(o) => {
                assert_ne!(o, 1);
                assert!(self.held[id].remove(&o));
            }
            Call::Read(o, f) => {
                assert!(self.held[id].contains(&o));
                read_values.insert(self.heap[o].unwrap()[f]);
            }
            Call::Write(o, _, v) => {
                assert!(self.held[id].contains(&o));
                assert!(v == 0 || self.held[id].contains(&v));
            }
            Call::New => assert!(self.available() > 0 && self.held[id].len() < 6),
            Call::Rest => {}
        }
        let thread = &mut self.processes[id];
        let next = Op::parse(&thread.machine.answer(&call.line()));
        thread.running = Some(Flight {
            call,
            next,
            read_values,
            steps: 0,
            uninterrupted: 0,
            seen: Set::new(),
            freed_since_seen: Set::new(),
            taken: None,
            writes: 0,
        });
    }

    fn finish(&mut self, id: usize, result: Option<usize>) {
        let request = self.processes[id].running.take().unwrap();
        request.check_answer(result);
        if request.call == Call::Collect {
            assert!(self.due.is_empty(), "R2 overdue garbage {:?}", self.due);
            self.due = std::mem::take(&mut self.next_due);
        }
        if let Some(o @ 1..) = result {
            assert!(self.heap[o].is_some(), "R1 free result");
            self.held[id].insert(o);
            assert!(self.held[id].len() <= 6);
        }
    }

    fn reclaim(&mut self, id: usize, o: usize) {
        assert_eq!(id, self.collector());
        assert!(self.heap[o].is_some(), "R1 double free");
        assert!(!self.reachable(false).contains(&o), "R1 live free {o}");
        self.heap[o] = None;
        self.due.remove(&o);
        self.next_due.remove(&o);
        for process in &mut self.processes {
            if let Some(request) = &mut process.running
                && request.seen.contains(&o)
            {
                request.freed_since_seen.insert(o);
            }
        }
    }

    fn put(&mut self, id: usize, o: usize, f: usize, v: usize) {
        let request = self.processes[id].active();
        assert_eq!(
            request.call,
            Call::Write(o, f, v),
            "R3 unauthorized field change"
        );
        request.writes += 1;
        assert_eq!(request.writes, 1, "R3 duplicate write");
        self.heap[o].as_mut().unwrap()[f] = v;
        for process in &mut self.processes {
            if let Some(request) = &mut process.running
                && request.call == Call::Read(o, f)
            {
                request.read_values.insert(v);
            }
        }
    }

    fn take(&mut self, id: usize, choice: usize) -> String {
        let free = (2..self.heap.len())
            .filter(|&o| self.heap[o].is_none())
            .collect::<Vec<_>>();
        let o = free[choice % free.len()];
        let request = self.processes[id].active();
        assert_eq!(request.call, Call::New);
        assert!(request.taken.replace(o).is_none());
        self.heap[o] = Some([0; 2]);
        request.observe(o)
    }

    fn step(&mut self, id: usize, choice: usize) -> Op {
        let request = self.processes[id].active();
        let op = self.fault.inject(request.call, request.next);
        request.charge(op);
        let reply = match op {
            Op::Load(w) => self.words[w].to_string(),
            Op::Store(w, v) => {
                self.words[w] = v;
                "ok".into()
            }
            Op::Cas(w, x, y) => {
                let seen = self.words[w];
                if seen == x {
                    self.words[w] = y;
                }
                seen.to_string()
            }
            Op::Add(w, d) => {
                let seen = self.words[w];
                self.words[w] = seen.wrapping_add(d);
                seen.to_string()
            }
            Op::Get(o, f) => request.observe(self.heap[o].unwrap()[f]),
            Op::Put(o, f, v) => {
                self.put(id, o, f, v);
                "ok".into()
            }
            Op::Swap(o, f, x, y) => {
                let seen = self.heap[o].unwrap()[f];
                let reply = request.observe(seen);
                if seen == x {
                    self.put(id, o, f, y);
                }
                reply
            }
            Op::Take => self.take(id, choice),
            Op::Free(o) => {
                self.reclaim(id, o);
                "ok".into()
            }
            Op::Pause => {
                assert_eq!(id, self.collector());
                "ok".into()
            }
            Op::Done(value) => {
                self.finish(id, value);
                return op;
            }
        };
        if !matches!(
            (self.fault, id == self.collector()),
            (Fault::SpinApp, false) | (Fault::SpinCollector | Fault::EndlessPauses, true)
        ) {
            let process = &mut self.processes[id];
            process.active().next = Op::parse(&process.machine.answer(&reply));
        }
        op
    }

    fn finish_request(&mut self, id: usize, choice: usize) {
        while self.processes[id].running.is_some() {
            self.step(id, choice);
        }
    }

    fn run(&mut self, id: usize, call: Call) {
        self.start(id, call);
        self.finish_request(id, 0);
    }

    fn tick(&mut self, id: usize, plan: Plan) {
        if self.processes[id].running.is_some() {
            self.step(id, plan.choice);
        } else if id == self.collector() {
            self.start(id, Call::Collect);
        } else {
            self.start(id, plan.choose(self, id));
        }
    }

    fn until_pause(&mut self) {
        let gc = self.collector();
        if self.processes[gc].running.is_none() {
            self.start(gc, Call::Collect);
        }
        while self.processes[gc].running.is_some() {
            if self.step(gc, 0) == Op::Pause {
                break;
            }
        }
    }

    fn collect(&mut self) {
        let gc = self.collector();
        loop {
            self.until_pause();
            if self.processes[gc].running.is_none() {
                break;
            }
            for app in 0..gc {
                self.tick(app, Plan::default());
            }
        }
    }

    fn drain(&mut self) {
        if self.processes[self.collector()].running.is_some() {
            self.collect();
        }
        for app in 0..self.collector() {
            self.finish_request(app, 0);
        }
        self.collect();
        self.collect();
        for app in 0..self.collector() {
            self.finish_request(app, 0);
        }
        assert!(self.garbage().is_empty(), "R2 garbage after drain");
    }
}

#[derive(Clone, Copy, Debug, Default)]
enum Intent {
    #[default]
    Rest,
    New,
    Drop,
    Read,
    Write,
    Clear,
}

#[derive(Clone, Copy, Debug, Default)]
struct Plan {
    intent: Intent,
    object: usize,
    field: usize,
    choice: usize,
}

impl Plan {
    fn choose(self, world: &World, id: usize) -> Call {
        let held = &world.held[id];
        let pick = |n: usize| *held.iter().nth(n % held.len()).unwrap();
        let o = pick(self.object);
        let f = self.field;
        match self.intent {
            Intent::Rest => Call::Rest,
            Intent::New if held.len() < 6 && world.available() > 0 => Call::New,
            Intent::Write => Call::Write(o, f, pick(self.choice)),
            Intent::Clear => Call::Write(o, f, 0),
            Intent::Read if held.len() < 6 => Call::Read(o, f),
            Intent::Drop | Intent::Read | Intent::New if held.len() > 1 => {
                Call::Drop(pick(1 + self.object % (held.len() - 1)))
            }
            Intent::Drop | Intent::Read | Intent::New => Call::Read(o, f),
        }
    }
}

fn plans() -> impl Strategy<Value = Plan> {
    let intent = prop_oneof![
        Just(Intent::Rest),
        Just(Intent::New),
        Just(Intent::New),
        Just(Intent::Drop),
        Just(Intent::Drop),
        Just(Intent::Read),
        Just(Intent::Read),
        Just(Intent::Write),
        Just(Intent::Write),
        Just(Intent::Clear)
    ];
    (intent, 0..16usize, 0..=1usize, 0..16usize).prop_map(|(intent, object, field, choice)| Plan {
        intent,
        object,
        field,
        choice,
    })
}

#[derive(Clone, Copy, Debug)]
enum Turn {
    App(usize, usize, Plan),
    Collector(usize),
    UntilPause,
}

impl Turn {
    fn run(self, world: &mut World) {
        let gc = world.collector();
        match self {
            Self::App(i, count, plan) => {
                for _ in 0..count {
                    world.tick(i % gc, plan);
                }
            }
            Self::Collector(count) => {
                for _ in 0..count {
                    world.tick(gc, Plan::default());
                }
            }
            Self::UntilPause => world.until_pause(),
        }
    }
}

fn turns() -> impl Strategy<Value = Turn> {
    prop_oneof![
        7 => (0usize..4, 1usize..=12, plans()).prop_map(|(id,n,p)| Turn::App(id,n,p)),
        2 => (1usize..=12).prop_map(Turn::Collector),
        1 => Just(Turn::UntilPause),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(5000))]

    #[test]
    fn preempt_after_any_operation(apps in 1usize..=4, objects in 4usize..=16,
        base in 0usize..=1, schedule in prop::collection::vec(turns(), 0..200)) {
        let mut world = World::new(apps, objects, base);
        for turn in schedule { turn.run(&mut world); }
        world.drain();
    }

    #[test]
    fn busy_round_robin(apps in 1usize..=4, objects in 4usize..=16,
        rounds in prop::collection::vec((0usize..5, prop::array::uniform4(plans()),1usize..=8), 0..80)) {
        let mut world = World::new(apps, objects, 0);
        for (start, plans, length) in rounds {
            for _ in 0..length {
                for offset in 0..=apps {
                    let id = (start + offset) % (apps+1);
                    world.tick(id, plans[id % 4]);
                }
            }
        }
        world.drain();
    }
}

#[test]
#[should_panic(expected = "R1 live free")]
fn catches_lost_root_report() {
    let mut world = World::new(1, 4, 0);
    world.run(0, Call::New);
    world.fault = Fault::ForgetRoots;
    world.collect();
}

#[test]
#[should_panic(expected = "R1 double free")]
fn catches_duplicate_free() {
    let mut world = World::new(1, 4, 0);
    world.run(0, Call::New);
    world.run(0, Call::Drop(2));
    world.fault = Fault::DoubleFree;
    world.collect();
}

fn premature_free(world: &mut World) {
    world.fault = Fault::ReclaimPending;
    world.start(world.collector(), Call::Collect);
    world.step(world.collector(), 0);
    world.finish_request(0, 0);
}

#[test]
#[should_panic(expected = "R1 stale answer")]
fn catches_reclaimed_allocation() {
    let mut world = World::new(1, 4, 0);
    world.start(0, Call::New);
    while world.step(0, 0) != Op::Take {}
    premature_free(&mut world);
}

#[test]
#[should_panic(expected = "R1 stale answer")]
fn catches_reclaimed_read_even_after_reuse() {
    let mut world = World::new(2, 4, 0);
    world.run(1, Call::New);
    world.run(1, Call::Write(1, 1, 2));
    world.run(1, Call::Drop(2));
    world.start(0, Call::Read(1, 1));
    while world.step(0, 0) != Op::Get(1, 1) {}
    world.run(1, Call::Write(1, 1, 0));
    world.fault = Fault::ReclaimPending;
    world.start(2, Call::Collect);
    world.step(2, 0);
    world.run(1, Call::New);
    world.finish_request(0, 0);
}

#[test]
#[should_panic(expected = "R2 overdue garbage")]
fn catches_omitted_free() {
    let mut world = World::new(1, 4, 0);
    world.run(0, Call::New);
    world.run(0, Call::Drop(2));
    world.fault = Fault::Leak;
    world.collect();
    world.collect();
}

#[test]
#[should_panic(expected = "R3 invented value")]
fn catches_wrong_read() {
    let mut world = World::new(1, 4, 0);
    world.fault = Fault::Fabricate;
    world.run(0, Call::Read(1, 1));
}

#[test]
#[should_panic(expected = "R3 missing write")]
fn catches_skipped_write() {
    let mut world = World::new(1, 4, 0);
    world.fault = Fault::SkipWrite;
    world.run(0, Call::Write(1, 1, 1));
}

#[test]
#[should_panic(expected = "R3 duplicate write")]
fn catches_repeated_write() {
    let mut world = World::new(1, 4, 0);
    world.fault = Fault::RepeatWrite;
    world.run(0, Call::Write(1, 1, 1));
}

#[test]
#[should_panic(expected = "R3 unauthorized field change")]
fn catches_wrong_field() {
    let mut world = World::new(1, 4, 0);
    world.fault = Fault::MisplaceWrite;
    world.run(0, Call::Write(1, 1, 1));
}

#[test]
#[should_panic(expected = "R3 unauthorized field change")]
fn catches_unrequested_write() {
    let mut world = World::new(1, 4, 0);
    world.fault = Fault::StrayWrite;
    world.run(0, Call::Rest);
}

#[test]
#[should_panic(expected = "R4 app limit")]
fn catches_stalled_app() {
    let mut world = World::new(1, 4, 0);
    world.fault = Fault::SpinApp;
    world.run(0, Call::Rest);
}

#[test]
#[should_panic(expected = "R5 missing pause")]
fn catches_busy_wait() {
    let mut world = World::new(1, 4, 0);
    world.fault = Fault::SpinCollector;
    world.collect();
}

#[test]
#[should_panic(expected = "R5 total limit")]
fn catches_unending_collection() {
    let mut world = World::new(1, 4, 0);
    world.fault = Fault::EndlessPauses;
    world.collect();
}

fn begin_scan(world: &mut World) {
    let gc = world.collector();
    world.start(gc, Call::Collect);
    assert_eq!(world.step(gc, 0), Op::Store(0, 1));
    for app in 0..gc {
        world.run(app, Call::Rest);
    }
    while world.processes[gc].active().next != Op::Get(1, 0) {
        world.step(gc, 0);
    }
}

fn linked_pair() -> World {
    let mut world = World::new(2, 4, 0);
    world.run(0, Call::New);
    world.run(0, Call::New);
    world.run(0, Call::Write(2, 1, 3));
    world.run(0, Call::Write(1, 1, 2));
    world.run(0, Call::Drop(2));
    world.run(0, Call::Drop(3));
    world
}

#[test]
fn move_the_only_edge_behind_the_scanner() {
    let mut world = linked_pair();
    begin_scan(&mut world);
    assert_eq!(world.step(2, 0), Op::Get(1, 0));
    world.run(1, Call::Read(1, 1));
    world.run(0, Call::Write(1, 1, 0));
    world.run(1, Call::Write(1, 0, 2));
    world.run(1, Call::Drop(2));
    world.drain();
    assert_eq!(world.reachable(false), Set::from([1, 2, 3]));
}

#[test]
fn preempt_read_at_each_step_while_another_app_unlinks() {
    for before_clear in 0..=3 {
        for before_close in before_clear..=3 {
            let mut world = linked_pair();
            begin_scan(&mut world);
            world.start(1, Call::Read(1, 1));
            for _ in 0..before_clear {
                world.step(1, 0);
            }
            world.run(0, Call::Write(1, 1, 0));
            for _ in before_clear..before_close {
                world.step(1, 0);
            }
            world.until_pause();
            world.run(0, Call::Rest);
            for _ in 0..100 {
                world.until_pause();
            }
            world.drain();
            if before_clear >= 2 {
                assert_eq!(world.reachable(false), Set::from([1, 2, 3]));
            } else {
                assert_eq!(world.available(), 3);
            }
        }
    }
}

#[test]
fn new_object_after_allocation_check_keeps_its_children() {
    let mut world = linked_pair();
    begin_scan(&mut world);
    world.run(1, Call::Read(1, 1));
    world.run(0, Call::Write(1, 1, 0));
    world.start(1, Call::New);
    while world.step(1, 0) != Op::Take {}
    world.until_pause();
    world.finish_request(1, 0);
    world.run(1, Call::Write(4, 0, 2));
    world.run(1, Call::Drop(2));
    world.drain();
    assert_eq!(world.reachable(false), Set::from([1, 2, 3, 4]));
}

#[test]
fn drop_receipt_before_open_has_a_two_collection_deadline() {
    let mut world = linked_pair();
    world.run(0, Call::Read(1, 1));
    world.run(0, Call::Read(1, 1));
    world.run(0, Call::Write(1, 1, 0));
    world.start(0, Call::Drop(2));
    assert_eq!(world.garbage(), Set::from([2, 3]));
    world.collect();
    world.collect();
    assert_eq!(world.available(), 3);
}

#[test]
fn trace_reverse_cycle_then_reuse_each_slot_during_sweep() {
    let mut world = World::new(4, 16, 1);
    world.run(0, Call::New);
    world.run(0, Call::Write(1, 1, 2));
    for object in 3..=16 {
        world.run(0, Call::New);
        world.run(0, Call::Write(object, 0, object - 1));
        world.run(0, Call::Drop(object - 1));
    }
    world.run(0, Call::Read(1, 1));
    world.run(0, Call::Write(2, 1, 16));
    world.run(0, Call::Write(1, 1, 16));
    world.run(0, Call::Drop(2));
    world.run(0, Call::Drop(16));
    world.drain();
    assert_eq!(world.available(), 0);

    world.run(0, Call::Write(1, 1, 0));
    begin_scan(&mut world);
    let mut previous = 1;
    while world.processes[4].running.is_some() {
        match world.step(4, 0) {
            Op::Pause => {
                for app in 0..4 {
                    world.run(app, Call::Rest);
                }
            }
            Op::Free(o) => {
                world.run(0, Call::New);
                assert_eq!(world.heap[o], Some([0, 0]));
                world.run(0, Call::Write(previous, 1, o));
                if previous != 1 {
                    world.run(0, Call::Drop(previous));
                }
                previous = o;
            }
            Op::Get(..)
            | Op::Put(..)
            | Op::Swap(..)
            | Op::Take
            | Op::Load(_)
            | Op::Store(..)
            | Op::Cas(..)
            | Op::Add(..)
            | Op::Done(_) => {}
        }
    }
    assert_eq!(world.reachable(false).len(), 16);
    world.drain();
    world.run(0, Call::Drop(previous));
    world.run(0, Call::Write(1, 1, 0));
    world.drain();
    assert_eq!(world.available(), 15);
}
