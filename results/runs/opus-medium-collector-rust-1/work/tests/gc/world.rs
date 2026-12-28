use solution::{Machine, Patience};

pub const MAX_OBJECTS: usize = 16;
const TRACKED_WORDS: usize = 32;
const MAX_HELD: u32 = 6;
const APP_STEP_LIMIT: u32 = 40;
const PAUSELESS_LIMIT: u32 = 1500;
pub const COLLECT_LIMIT: u32 = 4000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Rule {
    R1,
    R2,
    R3,
    R4,
    R5,
    Protocol,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Broken {
    pub rule: Rule,
    pub what: String,
}

type Checked<T> = Result<T, Broken>;

fn ensure(holds: bool, rule: Rule, what: impl Fn() -> String) -> Checked<()> {
    if holds {
        Ok(())
    } else {
        Err(Broken { rule, what: what() })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fault {
    None,
    LosesShades,
    LosesHolds,
    HandshakeSeesNobody,
    ForgetsToUnlist,
    NeverStopsHolding,
    PutsTwice,
    NeverPuts,
    PutsWrongValue,
    ReadsWrongValue,
    AppSpins,
    CollectorWaitsForever,
    CollectorSpinsWithoutPause,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Request {
    Read(usize, usize),
    Write(usize, usize, usize),
    New,
    Drop(usize),
    Rest,
    Collect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Running {
    request: Request,
    op: Op,
    seen: u32,
    field_values: u32,
    puts: u32,
    steps: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Thread {
    machine: Machine,
    held: u32,
    running: Option<Running>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    Begin(usize, Request),
    Step(usize),
    Take(usize, usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Drops {
    KeepUntilDone,
    LoseAtOnce,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct World {
    fault: Fault,
    drops: Drops,
    objects: usize,
    fields: [[u8; 2]; MAX_OBJECTS + 1],
    free: u32,
    words: [u32; TRACKED_WORDS],
    threads: Vec<Thread>,
    garbage_before: u32,
    garbage_now: u32,
    pub collects: u32,
    pub collect_steps: u32,
    since_pause: u32,
}

fn bit(object: usize) -> u32 {
    1 << object
}

fn members(mask: u32) -> impl Iterator<Item = usize> {
    (0..=MAX_OBJECTS).filter(move |&object| mask & bit(object) != 0)
}

fn small(value: usize) -> u32 {
    u32::try_from(value).unwrap()
}

fn request_line(request: Request) -> String {
    match request {
        Request::Read(object, field) => format!("read {object} {field}"),
        Request::Write(object, field, new) => format!("write {object} {field} {new}"),
        Request::New => "new".to_owned(),
        Request::Drop(object) => format!("drop {object}"),
        Request::Rest => "rest".to_owned(),
        Request::Collect => "collect".to_owned(),
    }
}

fn parse_op(line: &str) -> Option<Op> {
    let mut tokens = line.split(' ');
    let head = tokens.next()?;
    let wide: Vec<u32> = tokens
        .map(|token| token.parse().ok())
        .collect::<Option<_>>()?;
    let n: Vec<usize> = wide
        .iter()
        .map(|&number| usize::try_from(number).unwrap())
        .collect();
    match (head, n.len()) {
        ("load", 1) => Some(Op::Load(n[0])),
        ("store", 2) => Some(Op::Store(n[0], wide[1])),
        ("cas", 3) => Some(Op::Cas(n[0], wide[1], wide[2])),
        ("add", 2) => Some(Op::Add(n[0], wide[1])),
        ("get", 2) => Some(Op::Get(n[0], n[1])),
        ("put", 3) => Some(Op::Put(n[0], n[1], n[2])),
        ("swap", 4) => Some(Op::Swap(n[0], n[1], n[2], n[3])),
        ("take", 0) => Some(Op::Take),
        ("free", 1) => Some(Op::Free(n[0])),
        ("pause", 0) => Some(Op::Pause),
        _ => None,
    }
}

impl World {
    pub fn new(
        apps: usize,
        objects: usize,
        patience: Patience,
        drops: Drops,
        fault: Fault,
    ) -> Self {
        let threads = (0..=apps)
            .map(|index| {
                let mut machine = Machine::with_patience(patience);
                let line = if index == apps {
                    format!("collector {apps} {objects}")
                } else {
                    format!("app {} {apps} {objects}", index + 1)
                };
                assert_eq!(machine.answer(&line), "done");
                Thread {
                    machine,
                    held: if index == apps { 0 } else { bit(1) },
                    running: None,
                }
            })
            .collect();
        Self {
            fault,
            drops,
            objects,
            fields: [[0; 2]; MAX_OBJECTS + 1],
            free: (2..=objects).map(bit).sum(),
            words: [0; TRACKED_WORDS],
            threads,
            garbage_before: 0,
            garbage_now: 0,
            collects: 0,
            collect_steps: 0,
            since_pause: 0,
        }
    }

    pub fn collector(&self) -> usize {
        self.threads.len() - 1
    }

    pub fn is_idle(&self, thread: usize) -> bool {
        self.threads[thread].running.is_none()
    }

    pub fn wants_pause(&self) -> bool {
        self.threads[self.collector()]
            .running
            .is_some_and(|running| running.op == Op::Pause)
    }

    pub fn step_commutes(&self, thread: usize, is_quiet: impl Fn(usize) -> bool) -> bool {
        let is_collector = thread == self.collector();
        self.threads[thread]
            .running
            .is_some_and(|running| match running.op {
                Op::Pause => true,
                Op::Add(..) => is_collector,
                Op::Load(word) => {
                    is_collector
                        && word >= 8
                        && (word % 8 == 0 || word % 8 > thread || is_quiet(word % 8 - 1))
                }
                Op::Store(..)
                | Op::Cas(..)
                | Op::Get(..)
                | Op::Put(..)
                | Op::Swap(..)
                | Op::Take
                | Op::Free(_) => false,
            })
    }

    pub fn free_objects(&self) -> Vec<usize> {
        members(self.free).collect()
    }

    pub fn is_taking(&self, thread: usize) -> bool {
        self.threads[thread]
            .running
            .is_some_and(|running| running.op == Op::Take)
    }

    pub fn requests(&self, thread: usize, fields: usize) -> Vec<Vec<Request>> {
        let held = self.threads[thread].held;
        let room = held.count_ones() < MAX_HELD;
        let news = self
            .threads
            .iter()
            .filter(|other| {
                other
                    .running
                    .is_some_and(|running| running.request == Request::New && running.seen == 0)
            })
            .count();
        let places = || members(held).flat_map(move |object| (0..fields).map(move |f| (object, f)));
        let mut kinds = Vec::new();
        if room {
            kinds.push(places().map(|(o, f)| Request::Read(o, f)).collect());
        }
        kinds.push(
            places()
                .flat_map(|(o, f)| members(held | 1).map(move |v| Request::Write(o, f, v)))
                .collect(),
        );
        if held != bit(1) {
            kinds.push(members(held & !bit(1)).map(Request::Drop).collect());
        }
        if room && self.free_objects().len() > news {
            kinds.push(vec![Request::New]);
        }
        kinds
    }

    fn reachable(&self, roots: u32) -> u32 {
        let mut live = roots & !1;
        let mut todo = live;
        while todo != 0 {
            let next = members(todo)
                .flat_map(|object| self.fields[object])
                .fold(0, |all, value| all | bit(usize::from(value)))
                & !1;
            todo = next & !live;
            live |= next;
        }
        live
    }

    fn held(&self) -> u32 {
        self.threads
            .iter()
            .fold(bit(1), |all, thread| all | thread.held)
    }

    fn garbage(&self) -> u32 {
        let seen = self
            .threads
            .iter()
            .filter_map(|thread| thread.running)
            .fold(0, |all, running| {
                let dropping = match (running.request, self.drops) {
                    (Request::Drop(object), Drops::KeepUntilDone) => bit(object),
                    _ => 0,
                };
                all | running.seen | dropping
            });
        let all: u32 = (1..=self.objects).map(bit).sum();
        all & !self.free & !self.reachable(self.held() | seen)
    }

    pub fn act(&mut self, action: Move) -> Checked<()> {
        match action {
            Move::Begin(thread, request) => self.begin(thread, request),
            Move::Step(thread) => {
                let choice = self.free.trailing_zeros();
                self.step(thread, usize::try_from(choice).unwrap())
            }
            Move::Take(thread, object) => self.step(thread, object),
        }
    }

    fn begin(&mut self, thread: usize, request: Request) -> Checked<()> {
        assert!(self.is_idle(thread));
        let mut field_values = 0;
        match request {
            Request::Drop(object) => self.threads[thread].held &= !bit(object) | bit(1),
            Request::Read(object, field) => {
                field_values = bit(usize::from(self.fields[object][field]));
            }
            Request::Collect => {
                self.garbage_before = self.garbage_now;
                self.garbage_now = self.garbage();
                self.collect_steps = 0;
            }
            Request::Write(..) | Request::New | Request::Rest => {}
        }
        let line = self.threads[thread].machine.answer(&request_line(request));
        let running = Running {
            request,
            op: Op::Pause,
            seen: 0,
            field_values,
            puts: 0,
            steps: 0,
        };
        self.receive(thread, running, &line)
    }

    fn receive(&mut self, thread: usize, mut running: Running, line: &str) -> Checked<()> {
        if let Some(op) = parse_op(line) {
            running.op = op;
            self.threads[thread].running = Some(running);
            return Ok(());
        }
        self.threads[thread].running = None;
        if let Some(value) = line.strip_prefix("done ") {
            let value: usize = value.parse().unwrap();
            let lies = self.fault == Fault::ReadsWrongValue
                && matches!(running.request, Request::Read(..));
            let value = if lies { usize::from(value == 0) } else { value };
            match running.request {
                Request::Read(..) => {
                    ensure(running.field_values & bit(value) != 0, Rule::R3, || {
                        format!("{running:?} answered {value}, which the field never had")
                    })?;
                }
                Request::New => ensure(value != 0, Rule::Protocol, || line.to_owned())?,
                Request::Write(..) | Request::Drop(_) | Request::Rest | Request::Collect => {
                    ensure(false, Rule::Protocol, || line.to_owned())?;
                }
            }
            if value != 0 {
                ensure(running.seen & bit(value) != 0, Rule::R1, || {
                    format!("{running:?} answered {value}, freed since it was seen")
                })?;
                self.threads[thread].held |= bit(value);
            }
            return Ok(());
        }
        ensure(line == "done", Rule::Protocol, || {
            format!("{running:?} printed {line}")
        })?;
        match running.request {
            Request::Write(..) => ensure(running.puts == 1, Rule::R3, || {
                format!("{running:?} wrote {} times", running.puts)
            }),
            Request::Collect => {
                self.collects += 1;
                ensure(self.garbage_before == 0, Rule::R2, || {
                    format!("garbage {:b} survived two collects", self.garbage_before)
                })
            }
            Request::Drop(_) | Request::Rest => Ok(()),
            Request::Read(..) | Request::New => ensure(false, Rule::Protocol, || {
                format!("{running:?} answered nothing")
            }),
        }
    }

    fn set_field(&mut self, object: usize, field: usize, new: usize) {
        self.fields[object][field] = u8::try_from(new).unwrap();
        for thread in &mut self.threads {
            if let Some(running) = &mut thread.running
                && running.request == Request::Read(object, field)
            {
                running.field_values |= bit(new);
            }
        }
    }

    fn put(
        &mut self,
        running: &mut Running,
        object: usize,
        field: usize,
        new: usize,
    ) -> Checked<()> {
        let wanted = Request::Write(object, field, new);
        ensure(running.request == wanted, Rule::R3, || {
            format!("{running:?} changed {object}.{field} to {new}")
        })?;
        running.puts += 1;
        ensure(running.puts == 1, Rule::R3, || {
            format!("{running:?} wrote twice")
        })?;
        self.set_field(object, field, new);
        Ok(())
    }

    fn step(&mut self, thread: usize, choice: usize) -> Checked<()> {
        let mut running = self.threads[thread].running.unwrap();
        let is_collector = thread == self.collector();
        running.steps += 1;
        if is_collector {
            running.steps = 0;
            self.collect_steps += 1;
            self.since_pause += 1;
            ensure(self.since_pause <= PAUSELESS_LIMIT, Rule::R5, || {
                "too long without a pause".to_owned()
            })?;
        } else {
            ensure(running.steps <= APP_STEP_LIMIT, Rule::R4, || {
                format!("{running:?} takes too long")
            })?;
        }
        let reply = match running.op {
            Op::Load(word) => {
                let activity = is_collector && (8..13).contains(&word);
                if activity && self.fault == Fault::HandshakeSeesNobody {
                    0
                } else if activity && self.fault == Fault::CollectorWaitsForever {
                    1
                } else {
                    self.words[word]
                }
            }
            Op::Store(word, new) => {
                let holds = (16..21).contains(&word);
                let ignored = (self.fault == Fault::LosesHolds && holds)
                    || (self.fault == Fault::LosesShades && (24..29).contains(&word))
                    || (self.fault == Fault::NeverStopsHolding
                        && holds
                        && new & self.words[word] == new);
                if !ignored {
                    self.words[word] = new;
                }
                0
            }
            Op::Cas(word, old, new) => {
                let seen = self.words[word];
                if seen == old {
                    self.words[word] = new;
                }
                seen
            }
            Op::Add(word, delta) => {
                let seen = self.words[word];
                if !(is_collector && self.fault == Fault::ForgetsToUnlist) {
                    self.words[word] = seen.wrapping_add(delta);
                }
                seen
            }
            Op::Get(object, field) => {
                let value = usize::from(self.fields[object][field]);
                running.seen |= bit(value) & !1;
                small(value)
            }
            Op::Put(object, field, new) => {
                if self.fault == Fault::PutsWrongValue {
                    self.put(&mut running, object, field, usize::from(new == 0))?;
                } else if self.fault != Fault::NeverPuts {
                    self.put(&mut running, object, field, new)?;
                }
                if self.fault == Fault::PutsTwice {
                    self.put(&mut running, object, field, new)?;
                }
                0
            }
            Op::Swap(object, field, old, new) => {
                let seen = usize::from(self.fields[object][field]);
                running.seen |= bit(seen) & !1;
                if seen == old {
                    self.put(&mut running, object, field, new)?;
                }
                small(seen)
            }
            Op::Take => {
                ensure(running.request == Request::New, Rule::Protocol, || {
                    "take outside new".to_owned()
                })?;
                assert!(self.free & bit(choice) != 0);
                self.free &= !bit(choice);
                running.seen |= bit(choice);
                small(choice)
            }
            Op::Free(object) => {
                ensure(is_collector, Rule::Protocol, || "app frees".to_owned())?;
                self.free(object)?;
                0
            }
            Op::Pause => {
                ensure(is_collector, Rule::Protocol, || "app pauses".to_owned())?;
                self.since_pause = 0;
                0
            }
        };
        let spins = (self.fault == Fault::AppSpins && !is_collector)
            || (self.fault == Fault::CollectorSpinsWithoutPause
                && is_collector
                && running.op != Op::Pause);
        if spins {
            self.threads[thread].running = Some(running);
            return Ok(());
        }
        let is_silent = matches!(
            running.op,
            Op::Store(..) | Op::Put(..) | Op::Free(_) | Op::Pause
        );
        let line = if is_silent {
            "ok".to_owned()
        } else {
            reply.to_string()
        };
        let line = self.threads[thread].machine.answer(&line);
        self.receive(thread, running, &line)
    }

    fn free(&mut self, object: usize) -> Checked<()> {
        ensure(self.free & bit(object) == 0, Rule::R1, || {
            format!("{object} is freed twice")
        })?;
        let live = self.reachable(self.held());
        ensure(live & bit(object) == 0, Rule::R1, || {
            format!("{object} is freed while live")
        })?;
        self.free |= bit(object);
        self.garbage_before &= !bit(object);
        self.garbage_now &= !bit(object);
        for thread in &mut self.threads {
            if let Some(running) = &mut thread.running {
                running.seen &= !bit(object);
            }
        }
        self.set_field(object, 0, 0);
        self.set_field(object, 1, 0);
        Ok(())
    }

    pub fn finish(&mut self, thread: usize) -> Checked<()> {
        while !self.is_idle(thread) {
            self.act(Move::Step(thread))?;
        }
        Ok(())
    }

    pub fn run(&mut self, thread: usize, request: Request) -> Checked<()> {
        self.act(Move::Begin(thread, request))?;
        self.finish(thread)
    }
}
