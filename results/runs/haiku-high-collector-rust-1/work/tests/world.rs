use proptest::collection::vec;
use proptest::prelude::*;
use proptest::test_runner::TestCaseError;
use solution::{AppIndex, Env, Field, Obj, Process, Request, Response, Value, Word};
use std::collections::BTreeSet;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::Duration;

const MAX_HOLDS: usize = 6;
const APP_STEP_LIMIT: u32 = 40;
const COLLECT_STEP_LIMIT: u32 = 4000;
const RUN_WITHOUT_PAUSE_LIMIT: u32 = 1500;
const WORDS: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Load(u32),
    Store(u32, u32),
    Add(u32, u32),
    Get(u32, usize),
    Put(u32, usize, u32),
    Take,
    Free(u32),
    Pause,
}

enum Event {
    Op(usize, Op),
    Done(usize, Response),
}

struct Remote {
    tid: usize,
    events: Sender<Event>,
    replies: Receiver<u32>,
}

impl Remote {
    fn call(&mut self, op: Op) -> u32 {
        self.events
            .send(Event::Op(self.tid, op))
            .expect("world is gone");
        self.replies.recv().expect("world is gone")
    }
}

fn field_index(field: Field) -> usize {
    match field {
        Field::Zero => 0,
        Field::One => 1,
    }
}

impl Env for Remote {
    fn load(&mut self, word: Word) -> u32 {
        self.call(Op::Load(word.number()))
    }

    fn store(&mut self, word: Word, value: u32) {
        self.call(Op::Store(word.number(), value));
    }

    fn add(&mut self, word: Word, delta: u32) -> u32 {
        self.call(Op::Add(word.number(), delta))
    }

    fn get(&mut self, obj: Obj, field: Field) -> Value {
        Obj::new(self.call(Op::Get(obj.number(), field_index(field))))
    }

    fn put(&mut self, obj: Obj, field: Field, value: Value) {
        let value = value.map_or(0, Obj::number);
        self.call(Op::Put(obj.number(), field_index(field), value));
    }

    fn take(&mut self) -> Obj {
        Obj::new(self.call(Op::Take)).expect("take returned no object")
    }

    fn free(&mut self, obj: Obj) {
        self.call(Op::Free(obj.number()));
    }

    fn pause(&mut self) {
        self.call(Op::Pause);
    }
}

#[allow(clippy::needless_pass_by_value)]
fn process_thread(
    tid: usize,
    requests: Receiver<Request>,
    events: Sender<Event>,
    replies: Receiver<u32>,
) {
    let mut env = Remote {
        tid,
        events: events.clone(),
        replies,
    };
    let mut process = Process::new();
    while let Ok(request) = requests.recv() {
        let response = process.handle(&mut env, request);
        if events.send(Event::Done(tid, response)).is_err() {
            return;
        }
    }
}

pub enum Source {
    Stream { values: Vec<u32>, next: usize },
    Prng(u64),
}

impl Source {
    pub fn stream(values: Vec<u32>) -> Self {
        Source::Stream { values, next: 0 }
    }

    pub fn prng(seed: u64) -> Self {
        Source::Prng(seed | 1)
    }

    fn draw(&mut self) -> Option<u32> {
        match self {
            Source::Stream { values, next } => {
                let value = values.get(*next).copied();
                *next += 1;
                value
            }
            Source::Prng(state) => {
                *state ^= *state << 13;
                *state ^= *state >> 7;
                *state ^= *state << 17;
                Some(u32::try_from(*state >> 32).unwrap_or(0))
            }
        }
    }
}

fn index_of(draw: u32, len: usize) -> usize {
    usize::try_from(draw).unwrap_or(0) % len
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Random,
    RoundRobin { collects: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Pending(Op),
    Running,
}

struct Inflight {
    request: Request,
    start: u64,
    ops: u32,
    seen: BTreeSet<u32>,
    stale: BTreeSet<u32>,
    puts: Vec<(u32, usize, u32)>,
}

struct Slot {
    phase: Phase,
    inflight: Option<Inflight>,
    requests: Sender<Request>,
    replies: Sender<u32>,
}

struct CollectRecord {
    start: u64,
    garbage: Vec<u32>,
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub violations: Vec<(&'static str, String)>,
    pub max_collect_ops: u32,
    pub max_run_without_pause: u32,
    pub collects_done: u32,
    pub requests_done: u32,
}

struct World {
    apps: usize,
    objects: u32,
    collector: usize,
    clock: u64,
    alloc: Vec<bool>,
    fields: Vec<[u32; 2]>,
    history: Vec<[Vec<(u64, u32)>; 2]>,
    words: Vec<u32>,
    holds: Vec<BTreeSet<u32>>,
    reserved: u32,
    free_log: Vec<(u64, u32)>,
    collects: Vec<CollectRecord>,
    slots: Vec<Slot>,
    events: Receiver<Event>,
    source: Source,
    decisions: u64,
    stall_until: Vec<u64>,
    violations: Vec<(&'static str, String)>,
    since_pause: u32,
    max_since_pause: u32,
    max_collect_ops: u32,
    collects_done: u32,
    requests_done: u32,
}

impl World {
    fn violate(&mut self, rule: &'static str, message: String) {
        self.violations.push((rule, message));
    }

    fn draw(&mut self) -> u32 {
        self.source.draw().unwrap_or(0)
    }

    fn set_field(&mut self, obj: u32, field: usize, value: u32) {
        let clock = self.clock;
        if let Some(cell) = self.fields.get_mut(usize::try_from(obj).unwrap_or(0)) {
            cell[field] = value;
        }
        if let Some(log) = self.history.get_mut(usize::try_from(obj).unwrap_or(0)) {
            log[field].push((clock, value));
        }
    }

    fn field_value(&self, obj: u32, field: usize) -> u32 {
        self.fields
            .get(usize::try_from(obj).unwrap_or(0))
            .map_or(0, |cell| cell[field])
    }

    fn is_allocated(&self, obj: u32) -> bool {
        self.alloc
            .get(usize::try_from(obj).unwrap_or(0))
            .copied()
            .unwrap_or(false)
    }

    fn live(&self) -> BTreeSet<u32> {
        let mut stack: Vec<u32> = self.holds.iter().flatten().copied().collect();
        let mut live = BTreeSet::new();
        while let Some(obj) = stack.pop() {
            if live.insert(obj) {
                for field in 0..2 {
                    let child = self.field_value(obj, field);
                    if child != 0 {
                        stack.push(child);
                    }
                }
            }
        }
        live
    }

    fn seen_by_requests(&self) -> BTreeSet<u32> {
        self.slots
            .iter()
            .filter_map(|slot| slot.inflight.as_ref())
            .flat_map(|inflight| inflight.seen.iter().copied())
            .collect()
    }

    fn garbage(&self) -> Vec<u32> {
        let live = self.live();
        let seen = self.seen_by_requests();
        (1..=self.objects)
            .filter(|obj| self.is_allocated(*obj) && !live.contains(obj) && !seen.contains(obj))
            .collect()
    }

    fn apply(&mut self, tid: usize, op: Op) -> u32 {
        self.clock += 1;
        let is_app = tid < self.collector;
        if let Some(inflight) = self.slots[tid].inflight.as_mut() {
            inflight.ops += 1;
        }
        if tid == self.collector {
            if op == Op::Pause {
                self.since_pause = 0;
            } else {
                self.since_pause += 1;
                self.max_since_pause = self.max_since_pause.max(self.since_pause);
            }
        }
        match op {
            Op::Load(word) => self.word(word),
            Op::Store(word, value) => {
                self.set_word(word, value);
                0
            }
            Op::Add(word, delta) => {
                let old = self.word(word);
                self.set_word(word, old.wrapping_add(delta));
                old
            }
            Op::Get(obj, field) => {
                let value = self.field_value(obj, field);
                if is_app
                    && value != 0
                    && let Some(inflight) = self.slots[tid].inflight.as_mut()
                {
                    inflight.seen.insert(value);
                }
                value
            }
            Op::Put(obj, field, value) => {
                if is_app && let Some(inflight) = self.slots[tid].inflight.as_mut() {
                    inflight.puts.push((obj, field, value));
                }
                self.set_field(obj, field, value);
                0
            }
            Op::Take => self.take(tid),
            Op::Free(obj) => {
                self.free(obj);
                0
            }
            Op::Pause => 0,
        }
    }

    fn word(&mut self, word: u32) -> u32 {
        if let Some(value) = usize::try_from(word).ok().and_then(|i| self.words.get(i)) {
            *value
        } else {
            self.violate("protocol", format!("word {word} out of range"));
            0
        }
    }

    fn set_word(&mut self, word: u32, value: u32) {
        match usize::try_from(word)
            .ok()
            .and_then(|i| self.words.get_mut(i))
        {
            Some(cell) => *cell = value,
            None => self.violate("protocol", format!("word {word} out of range")),
        }
    }

    fn take(&mut self, tid: usize) -> u32 {
        let free: Vec<u32> = (1..=self.objects)
            .filter(|obj| !self.is_allocated(*obj))
            .collect();
        if free.is_empty() {
            self.violate("protocol", "take with no free object".to_owned());
            return 0;
        }
        let draw = self.draw();
        let obj = free[index_of(draw, free.len())];
        if let Some(cell) = self.alloc.get_mut(usize::try_from(obj).unwrap_or(0)) {
            *cell = true;
        }
        self.reserved = self.reserved.saturating_sub(1);
        if tid < self.collector
            && let Some(inflight) = self.slots[tid].inflight.as_mut()
        {
            inflight.seen.insert(obj);
        }
        obj
    }

    fn free(&mut self, obj: u32) {
        let live = self.live();
        if !self.is_allocated(obj) {
            self.violate("R1", format!("free of object {obj} that is already free"));
        } else if live.contains(&obj) {
            self.violate("R1", format!("free of live object {obj}"));
        }
        if let Some(cell) = self.alloc.get_mut(usize::try_from(obj).unwrap_or(0)) {
            *cell = false;
        }
        self.set_field(obj, 0, 0);
        self.set_field(obj, 1, 0);
        self.free_log.push((self.clock, obj));
        for slot in &mut self.slots {
            if let Some(inflight) = slot.inflight.as_mut()
                && inflight.seen.contains(&obj)
            {
                inflight.stale.insert(obj);
            }
        }
    }

    fn decide(&mut self, tid: usize) -> Request {
        let holds: Vec<u32> = self.holds[tid].iter().copied().collect();
        let kind = self.draw() % 10;
        let pick = |world: &mut World| holds[index_of(world.draw(), holds.len())];
        let object = |n: u32| Obj::new(n).expect("held object is valid");
        let mut request = Request::Rest;
        if holds.is_empty() {
            return request;
        }
        match kind {
            0..=2 => {
                let obj = pick(self);
                let field = if self.draw().is_multiple_of(2) {
                    Field::Zero
                } else {
                    Field::One
                };
                let current = self.field_value(obj, usize::from(field == Field::One));
                let grows = current != 0 && !holds.contains(&current);
                if !(holds.len() >= MAX_HOLDS && grows) {
                    request = Request::Read {
                        obj: object(obj),
                        field,
                    };
                }
            }
            3..=4 => {
                let obj = pick(self);
                let field = if self.draw().is_multiple_of(2) {
                    Field::Zero
                } else {
                    Field::One
                };
                let choice = index_of(self.draw(), holds.len() + 1);
                let value = if choice == 0 {
                    None
                } else {
                    holds.get(choice - 1).map(|n| object(*n))
                };
                request = Request::Write {
                    obj: object(obj),
                    field,
                    value,
                };
            }
            5..=6 => {
                let free = (1..=self.objects)
                    .filter(|obj| !self.is_allocated(*obj))
                    .count();
                let free = u32::try_from(free).unwrap_or(u32::MAX);
                if free > self.reserved && holds.len() < MAX_HOLDS {
                    self.reserved += 1;
                    request = Request::New;
                }
            }
            7..=8 => {
                let droppable: Vec<u32> = holds.iter().copied().filter(|n| *n != 1).collect();
                if !droppable.is_empty() {
                    let obj = droppable[index_of(self.draw(), droppable.len())];
                    request = Request::Drop { obj: object(obj) };
                }
            }
            _ => {}
        }
        request
    }

    fn issue(&mut self, tid: usize, request: Request) {
        if request == Request::Collect {
            let garbage = self.garbage();
            self.collects.push(CollectRecord {
                start: self.clock,
                garbage,
            });
        }
        let start = self.clock;
        self.slots[tid].inflight = Some(Inflight {
            request,
            start,
            ops: 0,
            seen: BTreeSet::new(),
            stale: BTreeSet::new(),
            puts: Vec::new(),
        });
        if self.slots[tid].requests.send(request).is_err() {
            self.violate("protocol", "thread is gone".to_owned());
            return;
        }
        self.receive();
    }

    fn exec(&mut self, tid: usize) {
        let op = match self.slots[tid].phase {
            Phase::Pending(op) => op,
            Phase::Idle | Phase::Running => return,
        };
        self.slots[tid].phase = Phase::Running;
        let reply = self.apply(tid, op);
        if self.slots[tid].replies.send(reply).is_err() {
            self.violate("protocol", "thread is gone".to_owned());
            return;
        }
        self.receive();
    }

    fn receive(&mut self) {
        match self.events.recv_timeout(Duration::from_secs(20)) {
            Ok(Event::Op(tid, op)) => self.slots[tid].phase = Phase::Pending(op),
            Ok(Event::Done(tid, response)) => {
                self.finish(tid, response);
                self.slots[tid].phase = Phase::Idle;
            }
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                panic!("a process did not answer: deadlock in the program under test")
            }
        }
    }

    fn finish(&mut self, tid: usize, response: Response) {
        let Some(inflight) = self.slots[tid].inflight.take() else {
            self.violate("protocol", "answer without request".to_owned());
            return;
        };
        self.requests_done += 1;
        for obj in self.live() {
            if !self.is_allocated(obj) {
                self.violate("R1", format!("live object {obj} is free"));
            }
        }
        if let Response::Read(Some(answer)) = response
            && !self.is_allocated(answer.number())
        {
            self.violate(
                "R1",
                format!("read answered free object {}", answer.number()),
            );
        }
        if tid == self.collector {
            self.collects_done += 1;
            self.max_collect_ops = self.max_collect_ops.max(inflight.ops);
            let index = self.collects.len().saturating_sub(1);
            if index >= 1 {
                let now = self.clock;
                let (start, garbage) = match self.collects.get(index - 1) {
                    Some(earlier) => (earlier.start, earlier.garbage.clone()),
                    None => (0, Vec::new()),
                };
                for obj in garbage {
                    let freed = self
                        .free_log
                        .iter()
                        .any(|(time, freed)| *freed == obj && *time >= start && *time <= now);
                    if !freed {
                        self.violate(
                            "R2",
                            format!("garbage object {obj} was not freed by the next collect"),
                        );
                    }
                }
            }
            return;
        }
        if inflight.ops > APP_STEP_LIMIT {
            self.violate("R4", format!("request took {} steps", inflight.ops));
        }
        match (inflight.request, response) {
            (Request::Read { obj, field }, Response::Read(value)) => {
                let value_number = value.map_or(0, Obj::number);
                if let Some(stale) = value.filter(|v| inflight.stale.contains(&v.number())) {
                    self.violate(
                        "R1",
                        format!("read answered freed object {}", stale.number()),
                    );
                }
                let index = usize::from(field == Field::One);
                let history = self
                    .history
                    .get(usize::try_from(obj.number()).unwrap_or(0))
                    .map_or_else(Vec::new, |log| log[index].clone());
                if !had_value(&history, inflight.start, value_number) {
                    self.violate(
                        "R3",
                        format!(
                            "read of field {} {} answered {value_number} which it never had",
                            obj.number(),
                            index
                        ),
                    );
                }
                if let Some(held) = value {
                    self.holds[tid].insert(held.number());
                }
            }
            (Request::New, Response::Taken(obj)) => {
                if inflight.stale.contains(&obj.number()) {
                    self.violate("R1", format!("new answered freed object {}", obj.number()));
                }
                self.holds[tid].insert(obj.number());
            }
            (Request::Write { obj, field, value }, Response::Done) => {
                let index = usize::from(field == Field::One);
                let expected = (obj.number(), index, value.map_or(0, Obj::number));
                if inflight.puts != vec![expected] {
                    self.violate(
                        "R3",
                        format!(
                            "write did not write its value exactly once: {:?}",
                            inflight.puts
                        ),
                    );
                }
            }
            (Request::Drop { obj }, Response::Done) if obj != Obj::ONE => {
                self.holds[tid].remove(&obj.number());
            }
            _ => {}
        }
    }

    fn step_random(&mut self, source_exhausted: &mut bool, finish_collects: &mut u32) -> bool {
        let threads = self.apps + 1;
        let pending: Vec<usize> = (0..threads)
            .filter(|tid| matches!(self.slots[*tid].phase, Phase::Pending(_)))
            .collect();
        if *source_exhausted {
            if let Some(tid) = pending.first().copied() {
                self.exec(tid);
                return true;
            }
            if *finish_collects < 2 {
                *finish_collects += 1;
                let collector = self.collector;
                self.issue(collector, Request::Collect);
                return true;
            }
            return false;
        }
        self.decisions += 1;
        let now = self.decisions;
        let awake = |world: &World, tid: usize| world.stall_until[tid] <= now;
        let idle: Vec<usize> = (0..threads)
            .filter(|tid| self.slots[*tid].phase == Phase::Idle)
            .collect();
        let mut actions: Vec<(bool, usize)> = pending
            .iter()
            .filter(|tid| awake(self, **tid))
            .map(|tid| (true, *tid))
            .collect();
        actions.extend(
            idle.iter()
                .filter(|tid| awake(self, **tid))
                .map(|tid| (false, *tid)),
        );
        if actions.is_empty() {
            let mut all: Vec<(bool, usize)> = pending.iter().map(|tid| (true, *tid)).collect();
            all.extend(idle.iter().map(|tid| (false, *tid)));
            actions = all;
        }
        if actions.is_empty() {
            return false;
        }
        match self.source.draw() {
            None => *source_exhausted = true,
            Some(draw) => {
                let (is_exec, tid) = actions[index_of(draw, actions.len())];
                let stall = self.draw();
                if stall.is_multiple_of(25) {
                    let midway: Vec<usize> = (0..self.collector)
                        .filter(|app| {
                            self.slots[*app]
                                .inflight
                                .as_ref()
                                .is_some_and(|inflight| inflight.ops > 0)
                                && matches!(
                                    self.slots[*app].phase,
                                    Phase::Pending(Op::Add(..) | Op::Store(..) | Op::Put(..))
                                )
                        })
                        .collect();
                    let victim = if midway.is_empty() {
                        index_of(self.draw(), threads)
                    } else {
                        midway[index_of(self.draw(), midway.len())]
                    };
                    let length = u64::from(self.draw() % 400);
                    self.stall_until[victim] = now + length;
                }
                self.act(is_exec, tid);
            }
        }
        true
    }

    fn act(&mut self, is_exec: bool, tid: usize) {
        if is_exec {
            self.exec(tid);
        } else if tid == self.collector {
            self.issue(tid, Request::Collect);
        } else {
            let request = self.decide(tid);
            self.issue(tid, request);
        }
    }
}

fn had_value(history: &[(u64, u32)], start: u64, value: u32) -> bool {
    let at_start = history
        .iter()
        .rev()
        .find(|(time, _)| *time <= start)
        .map_or(0, |(_, seen)| *seen);
    at_start == value
        || history
            .iter()
            .any(|(time, seen)| *time > start && *seen == value)
}

fn setup(apps: u32, objects: u32, source: Source) -> World {
    let apps_usize = usize::try_from(apps).unwrap_or(1);
    let (events_tx, events) = channel();
    let mut slots = Vec::new();
    for tid in 0..=apps_usize {
        let (request_tx, request_rx) = channel();
        let (reply_tx, reply_rx) = channel();
        let thread_events = events_tx.clone();
        thread::spawn(move || process_thread(tid, request_rx, thread_events, reply_rx));
        slots.push(Slot {
            phase: Phase::Idle,
            inflight: None,
            requests: request_tx,
            replies: reply_tx,
        });
    }
    let mut holds = Vec::new();
    for _ in 0..apps_usize {
        holds.push(BTreeSet::from([1]));
    }
    let mut world = World {
        apps: apps_usize,
        objects,
        collector: apps_usize,
        clock: 0,
        alloc: vec![false; usize::try_from(objects + 1).unwrap_or(0)],
        fields: vec![[0, 0]; usize::try_from(objects + 1).unwrap_or(0)],
        history: vec![[vec![(0, 0)], vec![(0, 0)]]; usize::try_from(objects + 1).unwrap_or(0)],
        words: vec![0; WORDS],
        holds,
        reserved: 0,
        free_log: Vec::new(),
        collects: Vec::new(),
        slots,
        events,
        source,
        decisions: 0,
        stall_until: vec![0; apps_usize + 1],
        violations: Vec::new(),
        since_pause: 0,
        max_since_pause: 0,
        max_collect_ops: 0,
        collects_done: 0,
        requests_done: 0,
    };
    if let Some(cell) = world.alloc.get_mut(1) {
        *cell = true;
    }
    for tid in 0..apps_usize {
        let index = AppIndex::new(u32::try_from(tid + 1).unwrap_or(1)).expect("app index");
        world.issue(
            tid,
            Request::App {
                index,
                apps,
                objects,
            },
        );
        drain(&mut world);
    }
    let collector = world.collector;
    world.issue(collector, Request::Collector { apps, objects });
    drain(&mut world);
    world
}

fn run(apps: u32, objects: u32, source: Source, mode: Mode) -> Outcome {
    let mut world = setup(apps, objects, source);
    match mode {
        Mode::Random => {
            let mut exhausted = false;
            let mut finish_collects = 0;
            while world.step_random(&mut exhausted, &mut finish_collects) {
                if world.collects_done > 100_000 {
                    break;
                }
            }
        }
        Mode::RoundRobin { collects } => {
            let mut rounds: u64 = 0;
            while world.collects_done < collects && rounds < 2_000_000 {
                for tid in 0..=world.collector {
                    if matches!(world.slots[tid].phase, Phase::Pending(_)) {
                        world.exec(tid);
                    } else if world.slots[tid].phase == Phase::Idle {
                        world.act(false, tid);
                    }
                }
                rounds += 1;
            }
        }
    }
    Outcome {
        violations: world.violations,
        max_collect_ops: world.max_collect_ops,
        max_run_without_pause: world.max_since_pause,
        collects_done: world.collects_done,
        requests_done: world.requests_done,
    }
}

fn drain(world: &mut World) {
    loop {
        let next =
            (0..=world.apps).find(|tid| matches!(world.slots[*tid].phase, Phase::Pending(_)));
        match next {
            Some(tid) => world.exec(tid),
            None => break,
        }
    }
}

fn check(outcome: &Outcome, rule: &str) -> Result<(), TestCaseError> {
    let found: Vec<String> = outcome
        .violations
        .iter()
        .filter(|(name, _)| *name == rule || *name == "protocol")
        .map(|(name, message)| format!("{name}: {message}"))
        .take(5)
        .collect();
    prop_assert!(found.is_empty(), "{:?}", found);
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn r1_live_objects_stay_and_answers_are_not_freed(
        apps in 1u32..=4,
        objects in 4u32..=16,
        values in vec(any::<u32>(), 0..12000),
    ) {
        let outcome = run(apps, objects, Source::stream(values), Mode::Random);
        check(&outcome, "R1")?;
    }

    #[test]
    fn r2_garbage_is_freed_by_the_next_collect(
        apps in 1u32..=4,
        objects in 4u32..=16,
        values in vec(any::<u32>(), 0..12000),
    ) {
        let outcome = run(apps, objects, Source::stream(values), Mode::Random);
        check(&outcome, "R2")?;
    }

    #[test]
    fn r3_fields_are_honest(
        apps in 1u32..=4,
        objects in 4u32..=16,
        values in vec(any::<u32>(), 0..12000),
    ) {
        let outcome = run(apps, objects, Source::stream(values), Mode::Random);
        check(&outcome, "R3")?;
    }

    #[test]
    fn r4_apps_never_wait(
        apps in 1u32..=4,
        objects in 4u32..=16,
        values in vec(any::<u32>(), 0..12000),
    ) {
        let outcome = run(apps, objects, Source::stream(values), Mode::Random);
        check(&outcome, "R4")?;
    }

    #[test]
    fn r5_collections_end_under_fair_turns(
        apps in 1u32..=4,
        objects in 4u32..=16,
        seed in any::<u64>(),
    ) {
        let outcome = run(apps, objects, Source::prng(seed), Mode::RoundRobin { collects: 4 });
        check(&outcome, "R5")?;
        prop_assert!(outcome.collects_done >= 4, "only {} collects finished", outcome.collects_done);
        prop_assert!(
            outcome.max_collect_ops <= COLLECT_STEP_LIMIT,
            "a collect took {} steps",
            outcome.max_collect_ops
        );
        prop_assert!(
            outcome.max_run_without_pause <= RUN_WITHOUT_PAUSE_LIMIT,
            "{} collector steps without a pause",
            outcome.max_run_without_pause
        );
    }
}

#[test]
fn the_world_really_runs_requests_and_collections() {
    let values: Vec<u32> = (0..30000u32)
        .map(|n| n.wrapping_mul(2_654_435_761))
        .collect();
    let outcome = run(3, 8, Source::stream(values), Mode::Random);
    assert!(outcome.requests_done > 100, "{outcome:?}");
    assert!(outcome.collects_done > 2, "{outcome:?}");
    assert!(outcome.violations.is_empty(), "{:?}", outcome.violations);
}

fn finish_request(world: &mut World, tid: usize) {
    while let Phase::Pending(_) = world.slots[tid].phase {
        world.exec(tid);
    }
}

fn step_until_pause(world: &mut World, tid: usize) {
    while matches!(world.slots[tid].phase, Phase::Pending(op) if op != Op::Pause) {
        world.exec(tid);
    }
}

#[test]
fn directed_read_overtaken_by_overwrite_and_collect() {
    let mut world = setup(2, 6, Source::prng(7));
    let collector = world.collector;

    world.issue(0, Request::New);
    finish_request(&mut world, 0);
    let x = *world.holds[0]
        .iter()
        .find(|n| **n != 1)
        .expect("app 0 took an object");
    let x_obj = Obj::new(x).expect("valid");
    let one = Obj::ONE;

    world.issue(
        0,
        Request::Write {
            obj: one,
            field: Field::Zero,
            value: Some(x_obj),
        },
    );
    finish_request(&mut world, 0);
    world.issue(0, Request::Drop { obj: x_obj });
    finish_request(&mut world, 0);

    world.issue(
        1,
        Request::Read {
            obj: one,
            field: Field::Zero,
        },
    );
    for _ in 0..3 {
        world.exec(1);
    }
    assert!(
        matches!(world.slots[1].phase, Phase::Pending(Op::Store(..))),
        "{:?}",
        world.slots[1].phase
    );

    world.issue(
        0,
        Request::Write {
            obj: one,
            field: Field::Zero,
            value: None,
        },
    );
    finish_request(&mut world, 0);

    world.issue(collector, Request::Collect);
    step_until_pause(&mut world, collector);
    finish_request(&mut world, 1);
    finish_request(&mut world, collector);

    let outcome = Outcome {
        violations: world.violations.clone(),
        ..Outcome::default()
    };
    assert!(outcome.violations.is_empty(), "{:?}", outcome.violations);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn hot_contention_keeps_r1_r2_r3_r4(
        apps in 3u32..=4,
        objects in 4u32..=5,
        values in vec(any::<u32>(), 0..12000),
    ) {
        let outcome = run(apps, objects, Source::stream(values), Mode::Random);
        check(&outcome, "R1")?;
        check(&outcome, "R2")?;
        check(&outcome, "R3")?;
        check(&outcome, "R4")?;
    }
}

#[test]
fn directed_child_of_read_object_survives_collect_during_the_read() {
    let mut world = setup(2, 6, Source::prng(11));
    let collector = world.collector;
    let one = Obj::ONE;

    world.issue(0, Request::New);
    finish_request(&mut world, 0);
    let x = *world.holds[0]
        .iter()
        .find(|n| **n != 1)
        .expect("first object");
    let x_obj = Obj::new(x).expect("valid");
    world.issue(0, Request::New);
    finish_request(&mut world, 0);
    let c = *world.holds[0]
        .iter()
        .find(|n| **n != 1 && **n != x)
        .expect("second object");
    let c_obj = Obj::new(c).expect("valid");
    world.issue(
        0,
        Request::Write {
            obj: x_obj,
            field: Field::Zero,
            value: Some(c_obj),
        },
    );
    finish_request(&mut world, 0);
    world.issue(0, Request::Drop { obj: c_obj });
    finish_request(&mut world, 0);
    world.issue(
        0,
        Request::Write {
            obj: one,
            field: Field::Zero,
            value: Some(x_obj),
        },
    );
    finish_request(&mut world, 0);
    world.issue(0, Request::Drop { obj: x_obj });
    finish_request(&mut world, 0);

    world.issue(
        1,
        Request::Read {
            obj: one,
            field: Field::Zero,
        },
    );
    for _ in 0..3 {
        world.exec(1);
    }
    world.issue(
        0,
        Request::Write {
            obj: one,
            field: Field::Zero,
            value: None,
        },
    );
    finish_request(&mut world, 0);

    world.issue(collector, Request::Collect);
    step_until_pause(&mut world, collector);
    finish_request(&mut world, 1);
    finish_request(&mut world, collector);
    assert!(world.violations.is_empty(), "{:?}", world.violations);
}
