use std::collections::VecDeque;

const EPOCH_WORD: u32 = 0;
const ROOT: u32 = 1;
const FREE: u32 = 0;
const WHITE: u32 = 1;
const GREY: u32 = 2;
const BLACK: u32 = 3;

fn ack_word(app: u32) -> u32 {
    app
}

fn state_word(object: u32) -> u32 {
    8 + object
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Op {
    Load(u32),
    Store(u32, u32),
    Cas(u32, u32, u32),
    Get(u32, u32),
    Put(u32, u32, u32),
    Take,
    Free(u32),
    Pause,
}

impl Op {
    fn line(self) -> String {
        match self {
            Self::Load(word) => format!("load {word}"),
            Self::Store(word, value) => format!("store {word} {value}"),
            Self::Cas(word, old, new) => format!("cas {word} {old} {new}"),
            Self::Get(object, field) => format!("get {object} {field}"),
            Self::Put(object, field, value) => format!("put {object} {field} {value}"),
            Self::Take => "take".to_owned(),
            Self::Free(object) => format!("free {object}"),
            Self::Pause => "pause".to_owned(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Reply {
    Done,
    Value(u32),
}

impl Reply {
    fn line(self) -> String {
        match self {
            Self::Done => "done".to_owned(),
            Self::Value(value) => format!("done {value}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Handler {
    Discard,
    Epoch,
    ReadValue,
    WriteOld { object: u32, field: u32, value: u32 },
    Taken,
    Child,
    Shaded,
    Ack,
    Grey { object: u32 },
    Swept { object: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Action {
    Bump,
    WaitAcks,
    Decide,
    Pass,
    PassEnd,
    Sweep,
    Drop(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Step {
    Op(Op),
    Then(Op, Handler),
    Do(Action),
    Reply(Reply),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Role {
    #[default]
    Unset,
    App {
        index: u32,
    },
    Collector,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Machine {
    role: Role,
    apps: u32,
    objects: u32,
    held: Vec<u32>,
    acked: u32,
    epoch: u32,
    changed: bool,
    ready: bool,
    steps: VecDeque<Step>,
    pending: Option<Handler>,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        match self.pending.take() {
            Some(handler) => self.respond(handler, parse(line)),
            None => self.request(line),
        }
        self.run()
    }

    fn index(&self) -> u32 {
        match self.role {
            Role::App { index } => index,
            Role::Unset | Role::Collector => 0,
        }
    }

    fn request(&mut self, line: &str) {
        let mut words = line.split_whitespace();
        let verb = words.next().unwrap_or_default();
        let args: Vec<u32> = words.map(parse).collect();
        let arg = |i: usize| args.get(i).copied().unwrap_or(0);
        match verb {
            "app" => {
                self.role = Role::App { index: arg(0) };
                self.apps = arg(1);
                self.objects = arg(2);
                self.held = vec![ROOT];
                self.acked = 0;
                self.steps.push_back(Step::Reply(Reply::Done));
            }
            "collector" => {
                self.role = Role::Collector;
                self.apps = arg(0);
                self.objects = arg(1);
                self.epoch = 0;
                self.steps.push_back(Step::Reply(Reply::Done));
            }
            "rest" => self.app_request(&[Step::Reply(Reply::Done)]),
            "new" => self.app_request(&[Step::Then(Op::Take, Handler::Taken)]),
            "read" => self.app_request(&[Step::Then(Op::Get(arg(0), arg(1)), Handler::ReadValue)]),
            "write" => {
                let handler = Handler::WriteOld {
                    object: arg(0),
                    field: arg(1),
                    value: arg(2),
                };
                self.app_request(&[Step::Then(Op::Get(arg(0), arg(1)), handler)]);
            }
            "drop" => self.app_request(&[Step::Do(Action::Drop(arg(0))), Step::Reply(Reply::Done)]),
            "collect" => self.collect(),
            _ => self.steps.push_back(Step::Reply(Reply::Done)),
        }
    }

    fn app_request(&mut self, steps: &[Step]) {
        self.steps
            .push_back(Step::Then(Op::Load(EPOCH_WORD), Handler::Epoch));
        self.steps.extend(steps.iter().copied());
    }

    fn collect(&mut self) {
        for object in 2..=self.objects {
            self.steps
                .push_back(Step::Op(Op::Cas(state_word(object), BLACK, WHITE)));
        }
        self.steps.push_back(Step::Do(Action::Bump));
        self.steps.push_back(Step::Do(Action::WaitAcks));
        self.steps.push_back(Step::Do(Action::Pass));
        self.steps.push_back(Step::Reply(Reply::Done));
    }

    fn run(&mut self) -> String {
        loop {
            let Some(step) = self.steps.pop_front() else {
                return Reply::Done.line();
            };
            match step {
                Step::Op(op) => {
                    self.pending = Some(Handler::Discard);
                    return op.line();
                }
                Step::Then(op, handler) => {
                    self.pending = Some(handler);
                    return op.line();
                }
                Step::Do(action) => self.act(action),
                Step::Reply(reply) => return reply.line(),
            }
        }
    }

    fn push_front(&mut self, steps: Vec<Step>) {
        for step in steps.into_iter().rev() {
            self.steps.push_front(step);
        }
    }

    fn hold(&mut self, object: u32) {
        if !self.held.contains(&object) {
            self.held.push(object);
        }
    }

    fn respond(&mut self, handler: Handler, value: u32) {
        match handler {
            Handler::Discard => {}
            Handler::Epoch => {
                if value != self.acked {
                    self.acked = value;
                    let mut steps = Vec::new();
                    for &object in &self.held {
                        if object > ROOT {
                            steps.push(Step::Op(Op::Cas(state_word(object), WHITE, GREY)));
                        }
                    }
                    steps.push(Step::Op(Op::Store(ack_word(self.index()), value)));
                    self.push_front(steps);
                }
            }
            Handler::ReadValue => {
                if value != 0 {
                    self.hold(value);
                }
                self.push_front(vec![Step::Reply(Reply::Value(value))]);
            }
            Handler::WriteOld {
                object,
                field,
                value: new,
            } => {
                let mut steps = Vec::new();
                if value > ROOT {
                    steps.push(Step::Op(Op::Cas(state_word(value), WHITE, GREY)));
                }
                if new > ROOT {
                    steps.push(Step::Op(Op::Cas(state_word(new), WHITE, GREY)));
                }
                steps.push(Step::Op(Op::Put(object, field, new)));
                steps.push(Step::Reply(Reply::Done));
                self.push_front(steps);
            }
            Handler::Taken => {
                self.hold(value);
                self.push_front(vec![
                    Step::Op(Op::Store(state_word(value), BLACK)),
                    Step::Reply(Reply::Value(value)),
                ]);
            }
            Handler::Child => {
                if value > ROOT {
                    self.push_front(vec![Step::Then(
                        Op::Cas(state_word(value), WHITE, GREY),
                        Handler::Shaded,
                    )]);
                }
            }
            Handler::Shaded => {
                if value == WHITE {
                    self.changed = true;
                }
            }
            Handler::Ack => {
                if value != self.epoch {
                    self.ready = false;
                }
            }
            Handler::Grey { object } => {
                if value == GREY {
                    self.changed = true;
                    self.push_front(vec![
                        Step::Op(Op::Store(state_word(object), BLACK)),
                        Step::Then(Op::Get(object, 0), Handler::Child),
                        Step::Then(Op::Get(object, 1), Handler::Child),
                    ]);
                }
            }
            Handler::Swept { object } => {
                if value == WHITE {
                    self.push_front(vec![Step::Op(Op::Free(object))]);
                }
            }
        }
    }

    fn act(&mut self, action: Action) {
        match action {
            Action::Bump => {
                self.epoch += 1;
                let epoch = self.epoch;
                self.push_front(vec![Step::Op(Op::Store(EPOCH_WORD, epoch))]);
            }
            Action::WaitAcks => {
                self.ready = true;
                let mut steps = vec![Step::Op(Op::Pause)];
                for app in 1..=self.apps {
                    steps.push(Step::Then(Op::Load(ack_word(app)), Handler::Ack));
                }
                steps.push(Step::Do(Action::Decide));
                self.push_front(steps);
            }
            Action::Decide => {
                if !self.ready {
                    self.push_front(vec![Step::Do(Action::WaitAcks)]);
                }
            }
            Action::Pass => {
                self.changed = false;
                let mut steps = vec![
                    Step::Then(Op::Get(ROOT, 0), Handler::Child),
                    Step::Then(Op::Get(ROOT, 1), Handler::Child),
                ];
                for object in 2..=self.objects {
                    steps.push(Step::Then(
                        Op::Load(state_word(object)),
                        Handler::Grey { object },
                    ));
                }
                steps.push(Step::Op(Op::Pause));
                steps.push(Step::Do(Action::PassEnd));
                self.push_front(steps);
            }
            Action::PassEnd => {
                if self.changed {
                    self.push_front(vec![Step::Do(Action::Pass)]);
                } else {
                    self.push_front(vec![Step::Do(Action::Sweep)]);
                }
            }
            Action::Sweep => {
                let mut steps = Vec::new();
                for object in 2..=self.objects {
                    steps.push(Step::Then(
                        Op::Cas(state_word(object), WHITE, FREE),
                        Handler::Swept { object },
                    ));
                }
                self.push_front(steps);
            }
            Action::Drop(object) => self.held.retain(|&held| held != object),
        }
    }
}

fn parse(text: &str) -> u32 {
    text.trim().parse().unwrap_or(0)
}
