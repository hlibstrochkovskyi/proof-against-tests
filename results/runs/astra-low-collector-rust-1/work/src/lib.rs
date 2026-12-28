use std::str::SplitWhitespace;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct Objects(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Object(u32);

impl Object {
    fn bit(self) -> u32 {
        1 << (self.0 - 1)
    }
    fn allocation_word(self) -> u32 {
        8 + self.0
    }
}

impl Objects {
    fn include(&mut self, value: u32) {
        if value != 0 {
            self.0 |= Object(value).bit();
        }
    }
    fn first_except(self, excluded: Self) -> Option<Object> {
        let bits = self.0 & !excluded.0;
        (bits != 0).then(|| Object(bits.trailing_zeros() + 1))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct Round(u32);

impl Round {
    fn epoch(self) -> u32 {
        self.0 & !31
    }
    fn next_epoch(self) -> Self {
        Self(self.epoch().wrapping_add(32) & 0xffff)
    }
    fn report(self, roots: Objects) -> u32 {
        self.0 << 16 | roots.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Reply {
    Done,
    Value(u32),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum AppStep {
    Ready,
    Reading,
    Taking,
    Registering(Object),
    Writing,
    Poll(Reply),
    Publishing(Reply),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct App {
    slot: u32,
    held: Objects,
    history: Objects,
    round: Round,
    step: AppStep,
}

fn number(line: &str) -> u32 {
    line.parse().unwrap_or_default()
}
fn arg(parts: &mut SplitWhitespace<'_>) -> u32 {
    number(parts.next().unwrap_or_default())
}

impl App {
    fn poll(&mut self, reply: Reply) -> String {
        self.step = AppStep::Poll(reply);
        "load 0".into()
    }
    fn acquire(&mut self, v: u32) -> String {
        self.held.include(v);
        self.poll(Reply::Value(v))
    }
    fn answer(&mut self, line: &str) -> String {
        match self.step {
            AppStep::Ready => {
                let mut parts = line.split_whitespace();
                match parts.next() {
                    Some("read") => {
                        self.step = AppStep::Reading;
                        format!("get {} {}", arg(&mut parts), arg(&mut parts))
                    }
                    Some("write") => {
                        self.step = AppStep::Writing;
                        format!(
                            "put {} {} {}",
                            arg(&mut parts),
                            arg(&mut parts),
                            arg(&mut parts)
                        )
                    }
                    Some("new") => {
                        self.step = AppStep::Taking;
                        "take".into()
                    }
                    Some("drop") => {
                        self.held.0 &= !Object(arg(&mut parts)).bit();
                        self.poll(Reply::Done)
                    }
                    _ => self.poll(Reply::Done),
                }
            }
            AppStep::Reading => self.acquire(number(line)),
            AppStep::Taking => {
                let object = Object(number(line));
                self.step = AppStep::Registering(object);
                format!("store {} 1", object.allocation_word())
            }
            AppStep::Registering(o) => self.acquire(o.0),
            AppStep::Writing => self.poll(Reply::Done),
            AppStep::Poll(reply) => {
                let round = Round(number(line));
                if round.epoch() != self.round.epoch() {
                    self.history = Objects::default();
                }
                self.round = round;
                self.history.0 |= self.held.0;
                self.step = AppStep::Publishing(reply);
                format!("store {} {}", self.slot, round.report(self.history))
            }
            AppStep::Publishing(reply) => {
                self.step = AppStep::Ready;
                match reply {
                    Reply::Done => "done".into(),
                    Reply::Value(v) => format!("done {v}"),
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Scan {
    Ready,
    Candidate(Object),
    Announcing,
    Report(u32),
    Waiting(u32),
    Left(Object),
    Right(Object),
    Clearing(Object),
    Releasing,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Collector {
    apps: u32,
    limit: u32,
    round: Round,
    candidates: Objects,
    marked: Objects,
    scanned: Objects,
    step: Scan,
}

impl Collector {
    fn candidate(&mut self, o: Object) -> String {
        self.step = Scan::Candidate(o);
        format!("load {}", o.allocation_word())
    }
    fn announce(&mut self) -> String {
        self.step = Scan::Announcing;
        format!("store 0 {}", self.round.0)
    }
    fn report(&mut self, slot: u32) -> String {
        self.step = Scan::Report(slot);
        format!("load {slot}")
    }
    fn sweep(&mut self) -> String {
        if let Some(o) = self.candidates.first_except(self.marked) {
            self.candidates.0 &= !o.bit();
            self.step = Scan::Clearing(o);
            format!("store {} 0", o.allocation_word())
        } else {
            self.step = Scan::Ready;
            "done".into()
        }
    }
    fn trace(&mut self) -> String {
        if let Some(o) = self.marked.first_except(self.scanned) {
            self.step = Scan::Left(o);
            format!("get {} 0", o.0)
        } else {
            self.round.0 += 1;
            self.announce()
        }
    }
    fn answer(&mut self, line: &str) -> String {
        match self.step {
            Scan::Ready => {
                self.round = self.round.next_epoch();
                self.marked = Objects(1);
                self.scanned = Objects(0);
                self.candidates = Objects(0);
                self.candidate(Object(2))
            }
            Scan::Candidate(o) => {
                if line == "1" {
                    self.candidates.include(o.0);
                }
                if o.0 == self.limit {
                    self.announce()
                } else {
                    self.candidate(Object(o.0 + 1))
                }
            }
            Scan::Announcing => self.report(1),
            Scan::Waiting(slot) => self.report(slot),
            Scan::Report(slot) => {
                let report = number(line);
                if report >> 16 != self.round.0 {
                    self.step = Scan::Waiting(slot);
                    return "pause".into();
                }
                self.marked.0 |= report & 0xffff;
                if slot < self.apps {
                    self.report(slot + 1)
                } else if self.scanned == self.marked {
                    self.sweep()
                } else {
                    self.trace()
                }
            }
            Scan::Left(o) => {
                self.marked.include(number(line));
                self.step = Scan::Right(o);
                format!("get {} 1", o.0)
            }
            Scan::Right(o) => {
                self.marked.include(number(line));
                self.scanned.include(o.0);
                self.trace()
            }
            Scan::Clearing(o) => {
                self.step = Scan::Releasing;
                format!("free {}", o.0)
            }
            Scan::Releasing => self.sweep(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
enum Role {
    #[default]
    Start,
    Mutator(App),
    Gc(Collector),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Machine(Role);

impl Machine {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
    pub fn answer(&mut self, line: &str) -> String {
        match &mut self.0 {
            Role::Mutator(app) => app.answer(line),
            Role::Gc(gc) => gc.answer(line),
            Role::Start => {
                let mut parts = line.split_whitespace();
                self.0 = if parts.next() == Some("app") {
                    let id = arg(&mut parts);
                    Role::Mutator(App {
                        slot: 1 + id % arg(&mut parts),
                        held: Objects(1),
                        history: Objects(1),
                        round: Round(0),
                        step: AppStep::Ready,
                    })
                } else {
                    Role::Gc(Collector {
                        apps: arg(&mut parts),
                        limit: arg(&mut parts),
                        round: Round(0),
                        candidates: Objects(0),
                        marked: Objects(1),
                        scanned: Objects(0),
                        step: Scan::Ready,
                    })
                };
                "done".into()
            }
        }
    }
}
