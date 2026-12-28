use crate::protocol::{Answer, Field, Hold, Next, Obj, ObjSet, Op, Reply, Request, Slot, Word};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Marking {
    candidates: ObjSet,
    marked: ObjSet,
    unscanned: ObjSet,
}

impl Marking {
    fn new(candidates: ObjSet) -> Self {
        Self {
            candidates,
            marked: ObjSet::ROOT,
            unscanned: ObjSet::ROOT,
        }
    }

    fn unmarked(self) -> ObjSet {
        self.candidates.minus(self.marked)
    }

    fn mark(&mut self, found: ObjSet) {
        let fresh = found.intersection(self.unmarked());
        self.marked = self.marked.union(fresh);
        self.unscanned = self.unscanned.union(fresh);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Phase {
    Yielding,
    Clearing {
        left: ObjSet,
    },
    Surveying {
        left: ObjSet,
        born: ObjSet,
    },
    Scanning {
        marking: Marking,
        object: Obj,
        field: Field,
    },
    Watching {
        marking: Marking,
        app: Slot,
        read: Option<Hold>,
    },
    Pausing {
        marking: Marking,
        app: Slot,
        read: Hold,
    },
    Rooting {
        marking: Marking,
        app: Slot,
        roots: ObjSet,
    },
    Shading {
        marking: Marking,
        left: ObjSet,
        roots: ObjSet,
    },
    Retiring {
        object: Obj,
        left: ObjSet,
    },
    Freeing {
        left: ObjSet,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Collector {
    objects: ObjSet,
    phase: Option<Phase>,
}

impl Collector {
    pub fn new(last: Obj) -> Self {
        Self {
            objects: ObjSet::up_to(last).without(Obj::ROOT),
            phase: None,
        }
    }

    pub fn is_busy(&self) -> bool {
        self.phase.is_some()
    }

    pub fn request(&mut self, request: Option<Request>) -> Next {
        match request {
            Some(Request::Collect) => self.enter(Some((Phase::Yielding, Op::Pause))),
            Some(
                Request::App(_)
                | Request::Collector(_)
                | Request::Read(..)
                | Request::Write(..)
                | Request::New
                | Request::Drop(_)
                | Request::Rest,
            )
            | None => Next::Done(Answer::Done),
        }
    }

    pub fn reply(&mut self, reply: Reply) -> Next {
        let next = self.phase.and_then(|phase| self.advance(phase, reply));
        self.enter(next)
    }

    fn enter(&mut self, next: Option<(Phase, Op)>) -> Next {
        if let Some((phase, op)) = next {
            self.phase = Some(phase);
            Next::Do(op)
        } else {
            self.phase = None;
            Next::Done(Answer::Done)
        }
    }

    fn advance(&self, phase: Phase, reply: Reply) -> Option<(Phase, Op)> {
        match phase {
            Phase::Yielding => Some(clear(self.objects, self.objects)),
            Phase::Clearing { left } => Some(clear(left, self.objects)),
            Phase::Surveying { left, mut born } => {
                if let Some(object) = left.first()
                    && reply.number() != 0
                {
                    born = born.with(object);
                }
                let left = left.first().map_or(ObjSet::EMPTY, |o| left.without(o));
                Some(survey(left, born))
            }
            Phase::Scanning {
                mut marking,
                object,
                field,
            } => {
                if let Some(child) = Obj::new(reply.number()) {
                    marking.mark(ObjSet::EMPTY.with(child));
                }
                match field {
                    Field::Left => Some(scan_field(marking, object, Field::Right)),
                    Field::Right => Some(scan(marking)),
                }
            }
            Phase::Watching { marking, app, read } => {
                let now = Hold::decode(reply.number());
                let still_reading = now.is_reading() && read.is_none_or(|r| r.same_read(now));
                if still_reading {
                    Some((
                        Phase::Pausing {
                            marking,
                            app,
                            read: now,
                        },
                        Op::Pause,
                    ))
                } else {
                    Some(match app.next() {
                        Some(app) => watch(marking, app, None),
                        None => root(marking, Slot::FIRST, ObjSet::EMPTY),
                    })
                }
            }
            Phase::Pausing { marking, app, read } => Some(watch(marking, app, Some(read))),
            Phase::Rooting {
                marking,
                app,
                roots,
            } => {
                let roots = roots.union(Hold::decode(reply.number()).held);
                match app.next() {
                    Some(app) => Some(root(marking, app, roots)),
                    None => shade(marking, marking.unmarked().minus(roots), roots),
                }
            }
            Phase::Shading {
                marking,
                left,
                mut roots,
            } => {
                if let Some(object) = left.first()
                    && reply.number() != 0
                {
                    roots = roots.with(object);
                }
                let left = left.first().map_or(ObjSet::EMPTY, |o| left.without(o));
                shade(marking, left, roots)
            }
            Phase::Retiring { object, left } => Some((Phase::Freeing { left }, Op::Free(object))),
            Phase::Freeing { left } => sweep(left),
        }
    }
}

fn clear(left: ObjSet, objects: ObjSet) -> (Phase, Op) {
    match left.first() {
        Some(object) => (
            Phase::Clearing {
                left: left.without(object),
            },
            Op::Store(Word::Shade(object), 0),
        ),
        None => survey(objects, ObjSet::EMPTY),
    }
}

fn survey(left: ObjSet, born: ObjSet) -> (Phase, Op) {
    match left.first() {
        Some(object) => (
            Phase::Surveying { left, born },
            Op::Load(Word::Born(object)),
        ),
        None => scan(Marking::new(born)),
    }
}

fn scan(mut marking: Marking) -> (Phase, Op) {
    match marking.unscanned.first() {
        Some(object) => {
            marking.unscanned = marking.unscanned.without(object);
            scan_field(marking, object, Field::Left)
        }
        None => watch(marking, Slot::FIRST, None),
    }
}

fn scan_field(marking: Marking, object: Obj, field: Field) -> (Phase, Op) {
    (
        Phase::Scanning {
            marking,
            object,
            field,
        },
        Op::Get(object, field),
    )
}

fn watch(marking: Marking, app: Slot, read: Option<Hold>) -> (Phase, Op) {
    (
        Phase::Watching { marking, app, read },
        Op::Load(Word::Hold(app)),
    )
}

fn root(marking: Marking, app: Slot, roots: ObjSet) -> (Phase, Op) {
    (
        Phase::Rooting {
            marking,
            app,
            roots,
        },
        Op::Load(Word::Hold(app)),
    )
}

fn shade(mut marking: Marking, left: ObjSet, roots: ObjSet) -> Option<(Phase, Op)> {
    if let Some(object) = left.first() {
        return Some((
            Phase::Shading {
                marking,
                left,
                roots,
            },
            Op::Load(Word::Shade(object)),
        ));
    }
    marking.mark(roots);
    if marking.unscanned == ObjSet::EMPTY {
        sweep(marking.unmarked())
    } else {
        Some(scan(marking))
    }
}

fn sweep(left: ObjSet) -> Option<(Phase, Op)> {
    left.first().map(|object| {
        (
            Phase::Retiring {
                object,
                left: left.without(object),
            },
            Op::Store(Word::Born(object), 0),
        )
    })
}
