use proptest::prelude::*;
use solution::Machine;
use std::collections::{BTreeMap, BTreeSet};

const WORDS: usize = 128;
const MAX_HOLDS: usize = 6;
const REQUEST_OP_LIMIT: u32 = 40;
const COLLECT_OP_LIMIT: u32 = 4000;
const PAUSE_GAP_LIMIT: u32 = 1500;
const HANG_BUDGET: u32 = 200_000;

fn idx(value: u32) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Req {
    Rest,
    New,
    Read(u32, u32),
    Write(u32, u32, u32),
    Drop(u32),
    Collect,
}

impl Req {
    fn line(self) -> String {
        match self {
            Self::Rest => "rest".to_owned(),
            Self::New => "new".to_owned(),
            Self::Read(o, f) => format!("read {o} {f}"),
            Self::Write(o, f, v) => format!("write {o} {f} {v}"),
            Self::Drop(o) => format!("drop {o}"),
            Self::Collect => "collect".to_owned(),
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Obj {
    fields: [u32; 2],
    free: bool,
    frees: u64,
}

#[derive(Debug)]
struct Thread {
    machine: Machine,
    app: bool,
    holds: BTreeSet<u32>,
    running: Option<Req>,
    line: String,
    ops: u32,
    seen: BTreeMap<u32, u64>,
    last_get: Option<u32>,
    last_take: Option<u32>,
    puts: Vec<(u32, u32, u32)>,
}

struct World {
    objects: u32,
    words: Vec<u32>,
    heap: Vec<Obj>,
    threads: Vec<Thread>,
    rng: u64,
    fair: bool,
    app_issue: bool,
    collector_enabled: bool,
    violations: Vec<String>,
    snapshot_prev: Option<Vec<(u32, u64)>>,
    snapshot_check: Option<Vec<(u32, u64)>>,
    pause_gap: u32,
    max_pause_gap: u32,
    collects_done: u32,
    max_collect_ops: u32,
    max_request_ops: u32,
}

impl World {
    fn new(apps: u32, objects: u32, seed: u64, fair: bool) -> Self {
        let mut heap = vec![Obj::default(); idx(objects) + 1];
        for obj in heap.iter_mut().skip(1) {
            obj.free = true;
        }
        if let Some(root) = heap.get_mut(1) {
            root.free = false;
        }
        let mut world = Self {
            objects,
            words: vec![0; WORDS],
            heap,
            threads: Vec::new(),
            rng: seed | 1,
            fair,
            app_issue: true,
            collector_enabled: true,
            violations: Vec::new(),
            snapshot_prev: None,
            snapshot_check: None,
            pause_gap: 0,
            max_pause_gap: 0,
            collects_done: 0,
            max_collect_ops: 0,
            max_request_ops: 0,
        };
        let mut collector = Machine::new();
        let reply = collector.answer(&format!("collector {apps} {objects}"));
        assert_eq!(reply, "done");
        world.threads.push(Thread::new(collector, false));
        for index in 1..=apps {
            let mut machine = Machine::new();
            let reply = machine.answer(&format!("app {index} {apps} {objects}"));
            assert_eq!(reply, "done");
            let mut thread = Thread::new(machine, true);
            thread.holds.insert(1);
            world.threads.push(thread);
        }
        world
    }

    fn fail(&mut self, message: String) {
        self.violations.push(message);
    }

    fn rnd(&mut self) -> u64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        self.rng
    }

    fn pick(&mut self, count: usize) -> usize {
        let modulus = u64::try_from(count.max(1)).unwrap_or(1);
        idx(u32::try_from(self.rnd() % modulus).unwrap_or(0))
    }

    fn closure(&self, roots: BTreeSet<u32>) -> BTreeSet<u32> {
        let mut seen = BTreeSet::new();
        let mut stack: Vec<u32> = roots.into_iter().collect();
        while let Some(object) = stack.pop() {
            if object == 0 || !seen.insert(object) {
                continue;
            }
            if let Some(obj) = self.heap.get(idx(object)) {
                for value in obj.fields {
                    if value != 0 {
                        stack.push(value);
                    }
                }
            }
        }
        seen
    }

    fn live(&self) -> BTreeSet<u32> {
        let roots = self
            .threads
            .iter()
            .flat_map(|thread| thread.holds.iter().copied())
            .collect();
        self.closure(roots)
    }

    fn snapshot(&self) -> Vec<(u32, u64)> {
        let mut roots = BTreeSet::new();
        for thread in &self.threads {
            roots.extend(thread.holds.iter().copied());
            if thread.running.is_some() {
                roots.extend(thread.seen.keys().copied());
            }
        }
        let live = self.closure(roots);
        (1..=self.objects)
            .filter(|object| {
                let obj = &self.heap[idx(*object)];
                !obj.free && !live.contains(object)
            })
            .map(|object| (object, self.heap[idx(object)].frees))
            .collect()
    }

    fn pick_request(&mut self, t: usize) -> Option<Req> {
        let holds: Vec<u32> = self.threads[t].holds.iter().copied().collect();
        let free = (2..=self.objects)
            .filter(|object| self.heap[idx(*object)].free)
            .count();
        let waiting = self
            .threads
            .iter()
            .filter(|thread| thread.running == Some(Req::New) && thread.last_take.is_none())
            .count();
        let mut options = vec![Req::Rest];
        if holds.len() < MAX_HOLDS && free > waiting {
            options.push(Req::New);
        }
        if !holds.is_empty() && holds.len() < MAX_HOLDS {
            let object = holds[self.pick(holds.len())];
            let field = u32::try_from(self.pick(2)).unwrap_or(0);
            options.push(Req::Read(object, field));
        }
        if !holds.is_empty() {
            let object = holds[self.pick(holds.len())];
            let field = u32::try_from(self.pick(2)).unwrap_or(0);
            let choice = self.pick(holds.len() + 1);
            let value = if choice == 0 { 0 } else { holds[choice - 1] };
            options.push(Req::Write(object, field, value));
        }
        let droppable: Vec<u32> = holds
            .iter()
            .copied()
            .filter(|object| *object != 1)
            .collect();
        if !droppable.is_empty() {
            let object = droppable[self.pick(droppable.len())];
            options.push(Req::Drop(object));
        }
        let choice = self.pick(options.len());
        options.get(choice).copied()
    }

    fn issue(&mut self, t: usize) {
        let req = if t == 0 {
            self.snapshot_check = self.snapshot_prev.take();
            self.snapshot_prev = Some(self.snapshot());
            Req::Collect
        } else {
            match self.pick_request(t) {
                Some(req) => req,
                None => return,
            }
        };
        let thread = &mut self.threads[t];
        thread.ops = 0;
        thread.seen.clear();
        thread.last_get = None;
        thread.last_take = None;
        thread.puts.clear();
        thread.running = Some(req);
        let out = thread.machine.answer(&req.line());
        self.advance(t, out);
    }

    fn advance(&mut self, t: usize, out: String) {
        if out.starts_with("done") {
            self.finish(t, &out);
        } else {
            self.threads[t].line = out;
        }
    }

    fn execute(&mut self, t: usize) {
        let line = std::mem::take(&mut self.threads[t].line);
        if t == 0 {
            if line == "pause" {
                self.pause_gap = 0;
            } else {
                self.pause_gap += 1;
                self.max_pause_gap = self.max_pause_gap.max(self.pause_gap);
            }
        }
        let response = self.perform(t, &line);
        self.threads[t].ops += 1;
        let out = self.threads[t].machine.answer(&response);
        self.advance(t, out);
    }

    fn step(&mut self, t: usize) {
        if self.threads[t].running.is_some() {
            self.execute(t);
        } else {
            let allowed = if t == 0 {
                self.collector_enabled
            } else {
                self.app_issue
            };
            if allowed {
                self.issue(t);
            }
        }
    }

    fn perform(&mut self, t: usize, line: &str) -> String {
        let words: Vec<&str> = line.split_whitespace().collect();
        let num = |i: usize| {
            words
                .get(i)
                .and_then(|word| word.parse::<u32>().ok())
                .unwrap_or(0)
        };
        let app = self.threads[t].app;
        let name = words.first().copied().unwrap_or("");
        match name {
            "load" => {
                let word = idx(num(1));
                if let Some(value) = self.words.get(word).copied() {
                    value.to_string()
                } else {
                    self.fail(format!("load of bad word {word}"));
                    "0".to_owned()
                }
            }
            "store" => {
                let word = idx(num(1));
                if let Some(slot) = self.words.get_mut(word) {
                    *slot = num(2);
                } else {
                    self.fail(format!("store to bad word {word}"));
                }
                "ok".to_owned()
            }
            "cas" => {
                let word = idx(num(1));
                let seen = self.words.get(word).copied().unwrap_or(0);
                if seen == num(2)
                    && let Some(slot) = self.words.get_mut(word)
                {
                    *slot = num(3);
                }
                seen.to_string()
            }
            "get" => {
                let (object, field) = (num(1), idx(num(2)));
                let value = self
                    .heap
                    .get(idx(object))
                    .and_then(|obj| obj.fields.get(field).copied());
                let Some(value) = value else {
                    self.fail(format!("get of bad field {object} {field}"));
                    return "0".to_owned();
                };
                if app && !self.threads[t].holds.contains(&object) {
                    self.fail(format!("app {t} read field of unheld object {object}"));
                }
                self.threads[t].last_get = Some(value);
                if value != 0 {
                    let frees = self.heap[idx(value)].frees;
                    self.threads[t].seen.insert(value, frees);
                }
                value.to_string()
            }
            "put" => {
                let (object, field, value) = (num(1), num(2), num(3));
                let expected = match self.threads[t].running {
                    Some(Req::Write(o, f, v)) => Some((o, f, v)),
                    Some(Req::Rest | Req::New | Req::Read(..) | Req::Drop(_) | Req::Collect)
                    | None => None,
                };
                if expected != Some((object, num(2), value)) {
                    self.fail(format!("put {object} {field} {value} outside its write"));
                }
                self.threads[t].puts.push((object, num(2), value));
                if !app || !self.threads[t].holds.contains(&object) {
                    self.fail(format!("put into unheld object {object}"));
                }
                if let Some(obj) = self.heap.get_mut(idx(object))
                    && let Some(slot) = obj.fields.get_mut(idx(num(2)))
                {
                    *slot = value;
                }
                "ok".to_owned()
            }
            "take" => {
                if !app {
                    self.fail("collector took an object".to_owned());
                }
                let free: Vec<u32> = (2..=self.objects)
                    .filter(|object| self.heap[idx(*object)].free)
                    .collect();
                if free.is_empty() {
                    self.fail("take with no free object".to_owned());
                    return "0".to_owned();
                }
                let object = free[self.pick(free.len())];
                let frees = self.heap[idx(object)].frees;
                self.heap[idx(object)].free = false;
                self.threads[t].seen.insert(object, frees);
                self.threads[t].last_take = Some(object);
                object.to_string()
            }
            "free" => {
                let object = num(1);
                if app {
                    self.fail("app freed an object".to_owned());
                }
                let reachable = self.live();
                if self.heap[idx(object)].free {
                    self.fail(format!("free of free object {object}"));
                } else if reachable.contains(&object) {
                    self.fail(format!("free of live object {object}"));
                }
                let freed = &mut self.heap[idx(object)];
                freed.free = true;
                freed.fields = [0, 0];
                freed.frees += 1;
                "ok".to_owned()
            }
            "pause" => "ok".to_owned(),
            _ => {
                self.fail(format!("unknown operation {line:?}"));
                "ok".to_owned()
            }
        }
    }

    fn answer_ok(&mut self, t: usize, object: u32) {
        let thread = &self.threads[t];
        let current = self.heap[idx(object)].frees;
        let fresh = thread.seen.get(&object) == Some(&current) && !self.heap[idx(object)].free;
        if !fresh {
            self.fail(format!(
                "answer names object {object} freed since it was seen"
            ));
        }
    }

    fn finish(&mut self, t: usize, out: &str) {
        let Some(req) = self.threads[t].running.take() else {
            self.fail("reply without a request".to_owned());
            return;
        };
        let words: Vec<&str> = out.split_whitespace().collect();
        let value = words.get(1).and_then(|word| word.parse::<u32>().ok());
        if words.first().copied() != Some("done") {
            self.fail(format!("bad reply {out:?}"));
        }
        match req {
            Req::Rest => {}
            Req::New => match value {
                Some(object) => {
                    if self.threads[t].last_take != Some(object) {
                        self.fail(format!("new answered {object} which was not taken"));
                    }
                    self.answer_ok(t, object);
                    self.threads[t].holds.insert(object);
                }
                None => self.fail(format!("new answered {out:?}")),
            },
            Req::Read(_, _) => match value {
                Some(read) => {
                    if self.threads[t].last_get != Some(read) {
                        self.fail(format!("read answered {read} which the field did not hold"));
                    }
                    if read != 0 {
                        self.answer_ok(t, read);
                        self.threads[t].holds.insert(read);
                    }
                }
                None => self.fail(format!("read answered {out:?}")),
            },
            Req::Write(object, field, value) => {
                if self.threads[t].puts != vec![(object, field, value)] {
                    self.fail(format!(
                        "write did not put exactly once: {:?}",
                        self.threads[t].puts
                    ));
                }
            }
            Req::Drop(object) => {
                if !self.threads[t].holds.remove(&object) {
                    self.fail(format!("drop of unheld object {object}"));
                }
            }
            Req::Collect => self.end_collect(),
        }
        let ops = self.threads[t].ops;
        if self.threads[t].app {
            self.max_request_ops = self.max_request_ops.max(ops);
            if ops > REQUEST_OP_LIMIT {
                self.fail(format!("app request took {ops} steps"));
            }
            if self.threads[t].holds.len() > MAX_HOLDS {
                self.fail("app holds more than six objects".to_owned());
            }
        }
        let thread = &mut self.threads[t];
        thread.seen.clear();
        thread.last_get = None;
        thread.last_take = None;
        thread.puts.clear();
    }

    fn end_collect(&mut self) {
        if let Some(snapshot) = self.snapshot_check.take() {
            for (object, frees) in snapshot {
                let obj = &self.heap[idx(object)];
                if !obj.free && obj.frees <= frees {
                    self.fail(format!(
                        "garbage object {object} was not freed by the next collect"
                    ));
                }
            }
        }
        self.collects_done += 1;
        let ops = self.threads[0].ops;
        self.max_collect_ops = self.max_collect_ops.max(ops);
        if self.fair && ops > COLLECT_OP_LIMIT {
            self.fail(format!("collect took {ops} steps"));
        }
    }

    fn run_until(&mut self, mut done: impl FnMut(&Self) -> bool) {
        let mut budget = HANG_BUDGET;
        while !done(self) {
            if budget == 0 {
                self.fail("the program hangs".to_owned());
                return;
            }
            budget -= 1;
            for t in 0..self.threads.len() {
                self.step(t);
                if done(self) {
                    return;
                }
            }
        }
    }

    fn settle(&mut self) {
        self.collector_enabled = false;
        self.run_until(|world| world.threads[0].running.is_none());
        let before = self.collects_done;
        self.collector_enabled = true;
        self.run_until(|world| world.collects_done > before);
        self.collector_enabled = false;
        self.app_issue = false;
        self.run_until(|world| world.threads.iter().all(|thread| thread.running.is_none()));
        if self.max_pause_gap > PAUSE_GAP_LIMIT {
            self.fail(format!(
                "collector ran {} steps without a pause",
                self.max_pause_gap
            ));
        }
    }
}

impl Thread {
    fn new(machine: Machine, app: bool) -> Self {
        Self {
            machine,
            app,
            holds: BTreeSet::new(),
            running: None,
            line: String::new(),
            ops: 0,
            seen: BTreeMap::new(),
            last_get: None,
            last_take: None,
            puts: Vec::new(),
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn adversarial_schedules_keep_every_rule(
        seed in any::<u64>(),
        apps in 1u32..=4,
        objects in 4u32..=16,
        schedule in prop::collection::vec(any::<u8>(), 0..1500),
    ) {
        let mut world = World::new(apps, objects, seed, false);
        let threads = world.threads.len();
        for byte in schedule {
            world.step(usize::from(byte) % threads);
        }
        world.settle();
        prop_assert!(world.violations.is_empty(), "{:?}", world.violations);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn fair_schedules_finish_each_collect_within_its_bound(
        seed in any::<u64>(),
        apps in 1u32..=4,
        objects in 4u32..=16,
        rounds in 1usize..2500,
    ) {
        let mut world = World::new(apps, objects, seed, true);
        let threads = world.threads.len();
        for round in 0..rounds {
            world.step(round % threads);
        }
        world.settle();
        prop_assert!(world.violations.is_empty(), "{:?}", world.violations);
        prop_assert!(world.max_collect_ops <= COLLECT_OP_LIMIT);
    }
}
