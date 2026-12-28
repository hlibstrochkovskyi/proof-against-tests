use std::collections::BTreeSet;
use std::fmt;

pub const MAX_OBJECTS: u32 = 16;
pub const MAX_APPS: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Obj(u32);

impl Obj {
    pub const ONE: Obj = Obj(1);

    pub fn new(number: u32) -> Option<Self> {
        (1..=MAX_OBJECTS).contains(&number).then_some(Self(number))
    }

    pub fn number(self) -> u32 {
        self.0
    }

    fn bit(self) -> u32 {
        1 << self.0
    }
}

pub type Value = Option<Obj>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Field {
    Zero,
    One,
}

impl Field {
    pub const ALL: [Field; 2] = [Field::Zero, Field::One];

    fn parse(text: &str) -> Option<Self> {
        match text {
            "0" => Some(Field::Zero),
            "1" => Some(Field::One),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct AppIndex(u32);

impl AppIndex {
    pub fn new(number: u32) -> Option<Self> {
        (1..=MAX_APPS).contains(&number).then_some(Self(number))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Word(u32);

impl Word {
    pub fn number(self) -> u32 {
        self.0
    }
}

fn version_word(obj: Obj) -> Word {
    Word(obj.0)
}

fn alloc_word(obj: Obj) -> Word {
    Word(MAX_OBJECTS + obj.0)
}

fn held_word(app: AppIndex) -> Word {
    Word(2 * MAX_OBJECTS + app.0)
}

fn counter_word(app: AppIndex) -> Word {
    Word(2 * MAX_OBJECTS + MAX_APPS + app.0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    App {
        index: AppIndex,
        apps: u32,
        objects: u32,
    },
    Collector {
        apps: u32,
        objects: u32,
    },
    Read {
        obj: Obj,
        field: Field,
    },
    Write {
        obj: Obj,
        field: Field,
        value: Value,
    },
    New,
    Drop {
        obj: Obj,
    },
    Rest,
    Collect,
}

fn number(text: &str) -> Option<u32> {
    text.parse().ok()
}

fn object(text: &str) -> Option<Obj> {
    Obj::new(number(text)?)
}

fn value(text: &str) -> Option<Value> {
    match number(text)? {
        0 => Some(None),
        other => Obj::new(other).map(Some),
    }
}

impl Request {
    pub fn parse(line: &str) -> Option<Request> {
        let mut parts = line.split_whitespace();
        let verb = parts.next()?;
        let rest: Vec<&str> = parts.collect();
        match (verb, rest.as_slice()) {
            ("app", [index, apps, objects]) => Some(Request::App {
                index: AppIndex::new(number(index)?)?,
                apps: number(apps)?,
                objects: number(objects)?,
            }),
            ("collector", [apps, objects]) => Some(Request::Collector {
                apps: number(apps)?,
                objects: number(objects)?,
            }),
            ("read", [obj, field]) => Some(Request::Read {
                obj: object(obj)?,
                field: Field::parse(field)?,
            }),
            ("write", [obj, field, value_text]) => Some(Request::Write {
                obj: object(obj)?,
                field: Field::parse(field)?,
                value: value(value_text)?,
            }),
            ("new", []) => Some(Request::New),
            ("drop", [obj]) => Some(Request::Drop { obj: object(obj)? }),
            ("rest", []) => Some(Request::Rest),
            ("collect", []) => Some(Request::Collect),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Response {
    Done,
    Read(Value),
    Taken(Obj),
}

impl fmt::Display for Response {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Response::Done => write!(f, "done"),
            Response::Read(None) => write!(f, "done 0"),
            Response::Read(Some(obj)) | Response::Taken(obj) => write!(f, "done {}", obj.0),
        }
    }
}

pub trait Env {
    fn load(&mut self, word: Word) -> u32;
    fn store(&mut self, word: Word, value: u32);
    fn add(&mut self, word: Word, delta: u32) -> u32;
    fn get(&mut self, obj: Obj, field: Field) -> Value;
    fn put(&mut self, obj: Obj, field: Field, value: Value);
    fn take(&mut self) -> Obj;
    fn free(&mut self, obj: Obj);
    fn pause(&mut self);
}

fn bump<E: Env>(env: &mut E, obj: Obj) {
    env.add(version_word(obj), 1);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AppState {
    index: AppIndex,
    held: u32,
    counter: u32,
}

impl AppState {
    fn new(index: AppIndex) -> Self {
        Self {
            index,
            held: Obj::ONE.bit(),
            counter: 0,
        }
    }

    fn begin<E: Env>(&mut self, env: &mut E) {
        self.counter = self.counter.wrapping_add(1);
        env.store(counter_word(self.index), self.counter);
    }

    fn end<E: Env>(&mut self, env: &mut E) {
        self.counter = self.counter.wrapping_add(1);
        env.store(counter_word(self.index), self.counter);
    }

    fn publish<E: Env>(&self, env: &mut E) {
        env.store(held_word(self.index), self.held);
    }

    fn acquire<E: Env>(&mut self, env: &mut E, obj: Obj) {
        bump(env, obj);
        self.held |= obj.bit();
        self.publish(env);
        bump(env, obj);
    }

    fn serve<E: Env>(&mut self, env: &mut E, request: Request) -> Response {
        match request {
            Request::Read { obj, field } => {
                self.begin(env);
                let value = env.get(obj, field);
                if let Some(seen) = value {
                    self.acquire(env, seen);
                }
                self.end(env);
                Response::Read(value)
            }
            Request::Write { obj, field, value } => {
                self.begin(env);
                if let Some(written) = value {
                    bump(env, written);
                }
                env.put(obj, field, value);
                if let Some(written) = value {
                    bump(env, written);
                }
                self.end(env);
                Response::Done
            }
            Request::New => {
                self.begin(env);
                let obj = env.take();
                bump(env, obj);
                env.store(alloc_word(obj), 1);
                self.held |= obj.bit();
                self.publish(env);
                bump(env, obj);
                self.end(env);
                Response::Taken(obj)
            }
            Request::Drop { obj } => {
                self.begin(env);
                if obj != Obj::ONE {
                    bump(env, obj);
                    self.held &= !obj.bit();
                    self.publish(env);
                    bump(env, obj);
                }
                self.end(env);
                Response::Done
            }
            Request::Rest => {
                self.begin(env);
                self.end(env);
                Response::Done
            }
            Request::App { .. } | Request::Collector { .. } | Request::Collect => Response::Done,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Role {
    #[default]
    Unassigned,
    App(AppState),
    Collector {
        apps: u32,
        objects: u32,
    },
}

#[derive(Debug, Default)]
pub struct Process {
    role: Role,
}

impl Process {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn handle<E: Env>(&mut self, env: &mut E, request: Request) -> Response {
        match request {
            Request::App { index, .. } => {
                let mut app = AppState::new(index);
                app.begin(env);
                app.publish(env);
                app.end(env);
                self.role = Role::App(app);
                Response::Done
            }
            Request::Collector { apps, objects } => {
                self.role = Role::Collector { apps, objects };
                Response::Done
            }
            Request::Collect => {
                if let Role::Collector { apps, objects } = self.role {
                    collect(env, apps, objects);
                }
                Response::Done
            }
            Request::Read { .. }
            | Request::Write { .. }
            | Request::New
            | Request::Drop { .. }
            | Request::Rest => match &mut self.role {
                Role::App(app) => app.serve(env, request),
                Role::Unassigned | Role::Collector { .. } => Response::Done,
            },
        }
    }
}

fn object_list(objects: u32) -> Vec<Obj> {
    (1..=objects).filter_map(Obj::new).collect()
}

fn app_list(apps: u32) -> Vec<AppIndex> {
    (1..=apps).filter_map(AppIndex::new).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry {
    obj: Obj,
    before: u32,
    after: u32,
    allocated: bool,
    zero: Value,
    one: Value,
}

impl Entry {
    fn child(&self, field: Field) -> Value {
        match field {
            Field::Zero => self.zero,
            Field::One => self.one,
        }
    }
}

fn await_apps<E: Env>(env: &mut E, apps: u32) {
    for app in app_list(apps) {
        let seen = env.load(counter_word(app));
        if seen % 2 == 1 {
            while env.load(counter_word(app)) == seen {
                env.pause();
            }
        }
    }
}

fn live_objects(entries: &[Entry], holds: &[u32]) -> BTreeSet<Obj> {
    let mut stack: Vec<Obj> = entries
        .iter()
        .filter(|entry| {
            entry.before != entry.after || holds.iter().any(|mask| mask & entry.obj.bit() != 0)
        })
        .map(|entry| entry.obj)
        .collect();
    let mut live = BTreeSet::new();
    while let Some(obj) = stack.pop() {
        if live.insert(obj) {
            let children = entries
                .iter()
                .find(|entry| entry.obj == obj)
                .map(|entry| [entry.child(Field::Zero), entry.child(Field::One)]);
            for child in children.into_iter().flatten().flatten() {
                stack.push(child);
            }
        }
    }
    live
}

fn collect<E: Env>(env: &mut E, apps: u32, objects: u32) {
    let mut entries: Vec<Entry> = object_list(objects)
        .into_iter()
        .map(|obj| Entry {
            obj,
            before: env.load(version_word(obj)),
            after: 0,
            allocated: false,
            zero: None,
            one: None,
        })
        .collect();
    let mut holds = Vec::new();
    for app in app_list(apps) {
        holds.push(env.load(held_word(app)));
    }
    for entry in &mut entries {
        entry.allocated = env.load(alloc_word(entry.obj)) == 1;
        entry.zero = env.get(entry.obj, Field::Zero);
        entry.one = env.get(entry.obj, Field::One);
    }
    await_apps(env, apps);
    for entry in &mut entries {
        entry.after = env.load(version_word(entry.obj));
    }
    let live = live_objects(&entries, &holds);
    let candidates: Vec<Entry> = entries
        .iter()
        .filter(|entry| {
            entry.allocated && entry.before == entry.after && !live.contains(&entry.obj)
        })
        .copied()
        .collect();
    await_apps(env, apps);
    for candidate in candidates {
        if env.load(version_word(candidate.obj)) == candidate.before {
            env.store(alloc_word(candidate.obj), 0);
            env.free(candidate.obj);
        }
    }
}
