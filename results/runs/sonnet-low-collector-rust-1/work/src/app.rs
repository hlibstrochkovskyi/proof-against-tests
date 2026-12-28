use crate::types::{Answer, AppId, Field, Obj, Op, Set, Step, Word};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Request {
    Read(Obj, Field),
    Write(Obj, Field, Option<Obj>),
    New,
    Drop(Obj),
    Rest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Source {
    Read(Obj, Field),
    New,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Got {
    Read(Option<Obj>),
    New(Obj),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Publish {
    Mask,
    Tag,
    Held,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Task {
    Idle,
    Single,
    Enter(Source),
    Epoch(Source),
    Fetch(Source, u32),
    Publish {
        got: Got,
        obj: Obj,
        epoch: u32,
        next: Publish,
    },
    Register(Obj),
    Leave(Option<Obj>),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct App {
    id: AppId,
    sequence: u32,
    held: Set,
    tag: u32,
    mask: Set,
    task: Task,
}

impl App {
    pub(crate) fn new(id: AppId) -> App {
        App {
            id,
            sequence: 0,
            held: Set::default(),
            tag: 0,
            mask: Set::default(),
            task: Task::Idle,
        }
    }

    pub(crate) fn is_idle(&self) -> bool {
        self.task == Task::Idle
    }

    pub(crate) fn start(&mut self, request: Request) -> Step {
        match request {
            Request::Read(obj, field) => self.enter(Source::Read(obj, field)),
            Request::New => self.enter(Source::New),
            Request::Write(obj, field, value) => {
                self.task = Task::Single;
                Step::Do(Op::Put(obj, field, value))
            }
            Request::Drop(obj) => {
                self.held = self.held.without(obj);
                self.task = Task::Single;
                Step::Do(Op::Store(Word::Held(self.id), self.held.word()))
            }
            Request::Rest => Step::Done(Answer::Nothing),
        }
    }

    fn enter(&mut self, source: Source) -> Step {
        self.sequence = self.sequence.wrapping_add(1);
        self.task = Task::Enter(source);
        Step::Do(Op::Store(Word::Seq(self.id), self.sequence))
    }

    fn leave(&mut self, result: Option<Obj>) -> Step {
        self.sequence = self.sequence.wrapping_add(1);
        self.task = Task::Leave(result);
        Step::Do(Op::Store(Word::Seq(self.id), self.sequence))
    }

    fn publish(&mut self, got: Got, obj: Obj, epoch: u32, next: Publish) -> Step {
        self.task = Task::Publish {
            got,
            obj,
            epoch,
            next,
        };
        Step::Do(match next {
            Publish::Mask => Op::Store(Word::Mask(self.id), self.mask.word()),
            Publish::Tag => Op::Store(Word::Tag(self.id), self.tag),
            Publish::Held => Op::Store(Word::Held(self.id), self.held.word()),
        })
    }

    fn shade(&mut self, got: Got, obj: Obj, epoch: u32) -> Step {
        if self.tag != epoch {
            self.tag = epoch;
            self.mask = Set::default();
        }
        self.mask = self.mask.with(obj);
        self.held = self.held.with(obj);
        self.publish(got, obj, epoch, Publish::Mask)
    }

    pub(crate) fn resume(&mut self, reply: u32) -> Step {
        match self.task {
            Task::Idle => Step::Done(Answer::Nothing),
            Task::Single => {
                self.task = Task::Idle;
                Step::Done(Answer::Nothing)
            }
            Task::Enter(source) => {
                self.task = Task::Epoch(source);
                Step::Do(Op::Load(Word::Epoch))
            }
            Task::Epoch(source) => {
                self.task = Task::Fetch(source, reply);
                Step::Do(match source {
                    Source::Read(obj, field) => Op::Get(obj, field),
                    Source::New => Op::Take,
                })
            }
            Task::Fetch(source, epoch) => match (source, Obj::new(reply)) {
                (Source::Read(..), Some(obj)) => self.shade(Got::Read(Some(obj)), obj, epoch),
                (Source::New, Some(obj)) => self.shade(Got::New(obj), obj, epoch),
                (Source::Read(..) | Source::New, None) => self.leave(None),
            },
            Task::Publish {
                got,
                obj,
                epoch,
                next,
            } => match (next, got) {
                (Publish::Mask, _) => self.publish(got, obj, epoch, Publish::Tag),
                (Publish::Tag, _) => self.publish(got, obj, epoch, Publish::Held),
                (Publish::Held, Got::Read(result)) => self.leave(result),
                (Publish::Held, Got::New(new)) => {
                    self.task = Task::Register(new);
                    Step::Do(Op::Store(Word::Allocated(new), 1))
                }
            },
            Task::Register(obj) => self.leave(Some(obj)),
            Task::Leave(result) => {
                self.task = Task::Idle;
                Step::Done(Answer::Reference(result))
            }
        }
    }
}
