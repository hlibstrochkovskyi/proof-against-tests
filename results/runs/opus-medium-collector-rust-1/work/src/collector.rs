use std::collections::VecDeque;

use crate::wire::{
    Activity, Answer, Epoch, Field, Input, Object, Objects, Output, Shade, Slot, Value, Word,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Patience(pub u16);

impl Patience {
    pub const USUAL: Self = Self(1400);

    fn after_one_poll(self) -> Option<Self> {
        self.0.checked_sub(1).map(Self)
    }
}

const SLOTS_WITHOUT_APP: usize = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Handshake {
    AllShade,
    AllSeenIsShaded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Request {
    slot: Slot,
    activity: Activity,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Marking {
    candidates: Objects,
    marked: Objects,
    scanned: Objects,
}

impl Marking {
    fn mark(&mut self, objects: Objects) {
        self.marked = self.marked.with(objects);
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Stage {
    Idle,
    Starting,
    Meeting(Slot, VecDeque<Request>),
    GreetingPauses(VecDeque<Request>, Patience),
    GreetingPolls(Request, VecDeque<Request>, Patience),
    Listing,
    Flipping(Objects),
    Sampling(Objects, Handshake, Slot, Vec<Request>),
    Pausing(Objects, Handshake, Request, Vec<Request>),
    Polling(Objects, Handshake, Request, Vec<Request>),
    LoadingHeld(Marking, Slot),
    LoadingShade(Marking, Slot),
    Scanning(Marking, Object, Field),
    Unlisting(Object, Objects),
    Freeing(Objects),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Collector {
    last: Slot,
    patience: Patience,
    epoch: Epoch,
    stage: Stage,
}

impl Collector {
    pub fn new(last: Slot, patience: Patience) -> Self {
        Self {
            last,
            patience,
            epoch: Epoch::START,
            stage: Stage::Idle,
        }
    }

    pub fn step(&mut self, input: Input) -> Option<Output> {
        let stage = std::mem::replace(&mut self.stage, Stage::Idle);
        let (stage, output) = match (stage, input) {
            (Stage::Idle, Input::Collect) => (Stage::Starting, Output::Pause),
            (Stage::Starting, Input::Ok) => meet(Slot::FIRST, VecDeque::new()),
            (Stage::Meeting(slot, mut waiting), Input::Number(word)) => {
                waiting.push_back(Request {
                    slot,
                    activity: Activity::from_word(word),
                });
                match slot.next_up_to(self.last) {
                    Some(next) => meet(next, waiting),
                    None => greet(waiting, self.patience),
                }
            }
            (Stage::GreetingPauses(mut waiting, patience), Input::Ok) => {
                let request = waiting.pop_front()?;
                (
                    Stage::GreetingPolls(request, waiting, patience),
                    Output::Load(Word::Activity(request.slot)),
                )
            }
            (Stage::GreetingPolls(request, mut waiting, patience), Input::Number(word)) => {
                if !Activity::from_word(word).has_finished_a_request_since(request.activity) {
                    waiting.push_back(request);
                }
                greet(waiting, patience)
            }
            (Stage::Listing, Input::Number(allocated)) => {
                self.epoch = self.epoch.next();
                (
                    Stage::Flipping(
                        Objects::from_word(allocated).without(Objects::only(Object::ROOT)),
                    ),
                    Output::Store(Word::Epoch, self.epoch.word()),
                )
            }
            (Stage::Flipping(candidates), Input::Ok) => {
                sample(candidates, Handshake::AllShade, Slot::FIRST, Vec::new())
            }

            (Stage::Sampling(candidates, handshake, slot, mut waiting), Input::Number(word)) => {
                let activity = Activity::from_word(word);
                if activity.is_busy() {
                    waiting.push(Request { slot, activity });
                }
                match slot.next_up_to(self.last) {
                    Some(next) => sample(candidates, handshake, next, waiting),
                    None => match waiting.pop() {
                        Some(request) => (
                            Stage::Pausing(candidates, handshake, request, waiting),
                            Output::Pause,
                        ),
                        None => finish(candidates, handshake),
                    },
                }
            }
            (Stage::Pausing(candidates, handshake, request, waiting), Input::Ok) => {
                poll(candidates, handshake, request, waiting)
            }
            (
                Stage::Polling(candidates, handshake, request, mut waiting),
                Input::Number(activity),
            ) => {
                if Activity::from_word(activity) == request.activity {
                    (
                        Stage::Pausing(candidates, handshake, request, waiting),
                        Output::Pause,
                    )
                } else {
                    match waiting.pop() {
                        Some(next) => poll(candidates, handshake, next, waiting),
                        None => finish(candidates, handshake),
                    }
                }
            }

            (Stage::LoadingHeld(mut marking, slot), Input::Number(held)) => {
                marking.mark(Objects::from_word(held));
                match slot.next_up_to(self.last) {
                    Some(next) => load_held(marking, next),
                    None => load_shade(marking, Slot::FIRST),
                }
            }
            (Stage::LoadingShade(mut marking, slot), Input::Number(word)) => {
                let shade = Shade::from_word(word);
                if shade.epoch == self.epoch {
                    marking.mark(shade.objects);
                }
                match slot.next_up_to(self.last) {
                    Some(next) => load_shade(marking, next),
                    None => scan_next(marking)
                        .unwrap_or_else(|| sweep(marking.candidates.without(marking.marked))),
                }
            }
            (Stage::Scanning(mut marking, object, field), Input::Number(seen)) => {
                marking.mark(Value::from_number(seen)?.0.into());
                match field {
                    Field::Zero => scan(marking, object, Field::One),
                    Field::One => {
                        marking.scanned = marking.scanned.with(Objects::only(object));
                        scan_next(marking).unwrap_or_else(|| load_shade(marking, Slot::FIRST))
                    }
                }
            }

            (Stage::Unlisting(object, rest), Input::Number(_)) => {
                (Stage::Freeing(rest), Output::Free(object))
            }
            (Stage::Freeing(rest), Input::Ok) => sweep(rest),
            _ => return None,
        };
        self.stage = stage;
        Some(output)
    }
}

type Next = (Stage, Output);

fn meet(slot: Slot, waiting: VecDeque<Request>) -> Next {
    (
        Stage::Meeting(slot, waiting),
        Output::Load(Word::Activity(slot)),
    )
}

fn greet(waiting: VecDeque<Request>, patience: Patience) -> Next {
    match patience.after_one_poll() {
        Some(left) if waiting.len() > SLOTS_WITHOUT_APP => {
            (Stage::GreetingPauses(waiting, left), Output::Pause)
        }
        _ => (Stage::Listing, Output::Load(Word::Allocated)),
    }
}

fn sample(candidates: Objects, handshake: Handshake, slot: Slot, waiting: Vec<Request>) -> Next {
    (
        Stage::Sampling(candidates, handshake, slot, waiting),
        Output::Load(Word::Activity(slot)),
    )
}

fn poll(
    candidates: Objects,
    handshake: Handshake,
    request: Request,
    waiting: Vec<Request>,
) -> Next {
    (
        Stage::Polling(candidates, handshake, request, waiting),
        Output::Load(Word::Activity(request.slot)),
    )
}

fn finish(candidates: Objects, handshake: Handshake) -> Next {
    match handshake {
        Handshake::AllShade => sample(
            candidates,
            Handshake::AllSeenIsShaded,
            Slot::FIRST,
            Vec::new(),
        ),
        Handshake::AllSeenIsShaded => load_held(
            Marking {
                candidates,
                marked: Objects::only(Object::ROOT),
                scanned: Objects::default(),
            },
            Slot::FIRST,
        ),
    }
}

fn load_held(marking: Marking, slot: Slot) -> Next {
    (
        Stage::LoadingHeld(marking, slot),
        Output::Load(Word::Held(slot)),
    )
}

fn load_shade(marking: Marking, slot: Slot) -> Next {
    (
        Stage::LoadingShade(marking, slot),
        Output::Load(Word::Shade(slot)),
    )
}

fn scan(marking: Marking, object: Object, field: Field) -> Next {
    (
        Stage::Scanning(marking, object, field),
        Output::Get(object, field),
    )
}

fn scan_next(marking: Marking) -> Option<Next> {
    marking
        .marked
        .without(marking.scanned)
        .first()
        .map(|object| scan(marking, object, Field::Zero))
}

fn sweep(garbage: Objects) -> Next {
    match garbage.first() {
        Some(object) => {
            let this = Objects::only(object);
            (
                Stage::Unlisting(object, garbage.without(this)),
                Output::Add(Word::Allocated, this.word().wrapping_neg()),
            )
        }
        None => (Stage::Idle, Output::Done(Answer::Plain)),
    }
}
