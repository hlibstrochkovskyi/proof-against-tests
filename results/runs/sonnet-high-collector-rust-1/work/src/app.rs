use crate::protocol::{Answer, Field, Hold, Next, Obj, Op, Reply, Request, Slot, Word};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Pending {
    Announcing(Obj, Field),
    Fetching,
    Publishing(Option<Obj>),
    Writing(Option<Obj>),
    Taking,
    Holding(Obj),
    Registering(Obj),
    Finishing,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct App {
    slot: Slot,
    hold: Hold,
    pending: Option<Pending>,
}

impl App {
    pub fn new(slot: Slot) -> Self {
        Self {
            slot,
            hold: Hold::START,
            pending: None,
        }
    }

    pub fn is_busy(&self) -> bool {
        self.pending.is_some()
    }

    fn publish(&self) -> Op {
        Op::Store(Word::Hold(self.slot), self.hold.encode())
    }

    fn wait(&mut self, pending: Pending, op: Op) -> Next {
        self.pending = Some(pending);
        Next::Do(op)
    }

    fn finish(&mut self, answer: Answer) -> Next {
        self.pending = None;
        Next::Done(answer)
    }

    pub fn request(&mut self, request: Option<Request>) -> Next {
        match request {
            Some(Request::Read(object, field)) => {
                self.hold.flip();
                let announce = self.publish();
                self.wait(Pending::Announcing(object, field), announce)
            }
            Some(Request::Write(object, field, value)) => {
                self.wait(Pending::Writing(value), Op::Put(object, field, value))
            }
            Some(Request::New) => self.wait(Pending::Taking, Op::Take),
            Some(Request::Drop(object)) => {
                if object != Obj::ROOT {
                    self.hold.held = self.hold.held.without(object);
                }
                let publish = self.publish();
                self.wait(Pending::Finishing, publish)
            }
            Some(Request::App(_) | Request::Collector(_) | Request::Rest | Request::Collect)
            | None => self.finish(Answer::Done),
        }
    }

    pub fn reply(&mut self, reply: Reply) -> Next {
        match self.pending {
            Some(Pending::Announcing(object, field)) => {
                self.wait(Pending::Fetching, Op::Get(object, field))
            }
            Some(Pending::Fetching) => {
                let value = Obj::new(reply.number());
                if let Some(object) = value {
                    self.hold.held = self.hold.held.with(object);
                }
                self.hold.flip();
                let publish = self.publish();
                self.wait(Pending::Publishing(value), publish)
            }
            Some(Pending::Publishing(value)) => self.finish(Answer::Value(value)),
            Some(Pending::Writing(Some(value))) => {
                self.wait(Pending::Finishing, Op::Store(Word::Shade(value), 1))
            }
            Some(Pending::Taking) => match Obj::new(reply.number()) {
                Some(object) => {
                    self.hold.held = self.hold.held.with(object);
                    let publish = self.publish();
                    self.wait(Pending::Holding(object), publish)
                }
                None => self.finish(Answer::Done),
            },
            Some(Pending::Holding(object)) => self.wait(
                Pending::Registering(object),
                Op::Store(Word::Born(object), 1),
            ),
            Some(Pending::Registering(object)) => self.finish(Answer::Value(Some(object))),
            Some(Pending::Writing(None) | Pending::Finishing) | None => self.finish(Answer::Done),
        }
    }
}
