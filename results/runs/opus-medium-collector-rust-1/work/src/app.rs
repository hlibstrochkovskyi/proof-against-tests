use crate::wire::{
    Activity, Answer, AppRequest, Epoch, Field, Input, Object, Objects, Output, Shade, Slot, Value,
    Word,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Stage {
    Idle,
    Entering(AppRequest),
    Reading,
    HoldingRead(Object),
    WriteLearnsEpoch(Object, Field, Option<Object>),
    WriteLearnsOld(Object, Field, Option<Object>),
    WriteShades(Object, Field, Option<Object>),
    Writing,
    DropLearnsEpoch(Object),
    DropShades(Object),
    Dropping,
    Taking,
    HoldingNew(Object),
    ListingNew(Object),
    Leaving(Answer),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct App {
    slot: Slot,
    activity: Activity,
    held: Objects,
    shade: Shade,
    stage: Stage,
}

impl App {
    pub fn new(slot: Slot) -> Self {
        Self {
            slot,
            activity: Activity::default(),
            held: Objects::default(),
            shade: Shade {
                epoch: Epoch::START,
                objects: Objects::default(),
            },
            stage: Stage::Idle,
        }
    }

    pub fn step(&mut self, input: Input) -> Option<Output> {
        let (stage, output) = match (self.stage, input) {
            (Stage::Idle, Input::Rest) => {
                self.activity = self.activity.rested();
                (Stage::Leaving(Answer::Plain), self.publish_activity())
            }
            (Stage::Idle, Input::App(request)) => (Stage::Entering(request), self.toggle()),

            (Stage::Entering(AppRequest::Read(object, field)), Input::Ok) => {
                (Stage::Reading, Output::Get(object, field))
            }
            (Stage::Reading, Input::Number(seen)) => match Value::from_number(seen)?.0 {
                None => self.leave(Answer::Value(None)),
                Some(object) => (Stage::HoldingRead(object), self.hold(object)),
            },
            (Stage::HoldingRead(object), Input::Ok) => self.leave(Answer::Value(Some(object))),

            (Stage::Entering(AppRequest::Write(object, field, new)), Input::Ok) => (
                Stage::WriteLearnsEpoch(object, field, new),
                Output::Load(Word::Epoch),
            ),
            (Stage::WriteLearnsEpoch(object, field, new), Input::Number(epoch)) => {
                self.enter_epoch(Epoch::from_word(epoch));
                (
                    Stage::WriteLearnsOld(object, field, new),
                    Output::Get(object, field),
                )
            }
            (Stage::WriteLearnsOld(object, field, new), Input::Number(old)) => {
                let touched = Objects::from(Value::from_number(old)?.0).with(new.into());
                (Stage::WriteShades(object, field, new), self.shade(touched))
            }
            (Stage::WriteShades(object, field, new), Input::Ok) => {
                (Stage::Writing, Output::Put(object, field, new))
            }

            (Stage::Entering(AppRequest::Drop(object)), Input::Ok) => {
                (Stage::DropLearnsEpoch(object), Output::Load(Word::Epoch))
            }
            (Stage::DropLearnsEpoch(object), Input::Number(epoch)) => {
                self.enter_epoch(Epoch::from_word(epoch));
                (Stage::DropShades(object), self.shade(Objects::only(object)))
            }
            (Stage::DropShades(object), Input::Ok) => {
                self.held = self.held.without(Objects::only(object));
                (Stage::Dropping, self.publish_held())
            }
            (Stage::Writing | Stage::Dropping, Input::Ok) => self.leave(Answer::Plain),

            (Stage::Entering(AppRequest::New), Input::Ok) => (Stage::Taking, Output::Take),
            (Stage::Taking, Input::Number(taken)) => {
                let object = Object::from_number(taken)?;
                (Stage::HoldingNew(object), self.hold(object))
            }
            (Stage::HoldingNew(object), Input::Ok) => (
                Stage::ListingNew(object),
                Output::Add(Word::Allocated, Objects::only(object).word()),
            ),
            (Stage::ListingNew(object), Input::Number(_)) => {
                self.leave(Answer::Value(Some(object)))
            }

            (Stage::Leaving(answer), Input::Ok) => (Stage::Idle, Output::Done(answer)),
            _ => return None,
        };
        self.stage = stage;
        Some(output)
    }

    fn toggle(&mut self) -> Output {
        self.activity = self.activity.toggled();
        self.publish_activity()
    }

    fn publish_activity(&self) -> Output {
        Output::Store(Word::Activity(self.slot), self.activity.word())
    }

    fn leave(&mut self, answer: Answer) -> (Stage, Output) {
        (Stage::Leaving(answer), self.toggle())
    }

    fn hold(&mut self, object: Object) -> Output {
        self.held = self.held.with(Objects::only(object));
        self.publish_held()
    }

    fn publish_held(&self) -> Output {
        Output::Store(Word::Held(self.slot), self.held.word())
    }

    fn enter_epoch(&mut self, epoch: Epoch) {
        if self.shade.epoch != epoch {
            self.shade = Shade {
                epoch,
                objects: Objects::default(),
            };
        }
    }

    fn shade(&mut self, objects: Objects) -> Output {
        self.shade.objects = self.shade.objects.with(objects);
        Output::Store(Word::Shade(self.slot), self.shade.word())
    }
}
