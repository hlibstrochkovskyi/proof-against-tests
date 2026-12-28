use crate::types::{Answer, AppId, Field, Obj, Op, Set, Step, Word};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Marks {
    allocated: Set,
    marked: Set,
    traced: Set,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Then {
    Roots,
    Shades(Marks),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Wait {
    Look,
    Pause(u32),
    Poll(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Task {
    Idle,
    Announce,
    Grace {
        app: AppId,
        wait: Wait,
        then: Then,
    },
    Roots {
        app: AppId,
        marked: Set,
    },
    Census {
        obj: Obj,
        marks: Marks,
    },
    Trace {
        obj: Obj,
        field: Field,
        marks: Marks,
    },
    ShadeTag {
        app: AppId,
        marks: Marks,
        found: Set,
    },
    ShadeMask {
        app: AppId,
        marks: Marks,
        found: Set,
    },
    Unregister {
        obj: Obj,
        rest: Set,
    },
    Free {
        rest: Set,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Collector {
    objects: u8,
    epoch: u32,
    task: Task,
}

impl Collector {
    pub(crate) fn new(objects: u8) -> Collector {
        Collector {
            objects,
            epoch: 0,
            task: Task::Idle,
        }
    }

    pub(crate) fn is_idle(&self) -> bool {
        self.task == Task::Idle
    }

    pub(crate) fn start(&mut self) -> Step {
        self.epoch = self.epoch.wrapping_add(1);
        self.task = Task::Announce;
        Step::Do(Op::Store(Word::Epoch, self.epoch))
    }

    fn look(&mut self, app: AppId, then: Then) -> Step {
        self.task = Task::Grace {
            app,
            wait: Wait::Look,
            then,
        };
        Step::Do(Op::Load(Word::Seq(app)))
    }

    fn passed(&mut self, app: AppId, then: Then) -> Step {
        if let Some(next) = app.next() {
            return self.look(next, then);
        }
        match then {
            Then::Roots => self.roots(AppId::FIRST, Set::default().with(Obj::ROOT)),
            Then::Shades(marks) => self.shade_tag(AppId::FIRST, marks, Set::default()),
        }
    }

    fn roots(&mut self, app: AppId, marked: Set) -> Step {
        self.task = Task::Roots { app, marked };
        Step::Do(Op::Load(Word::Held(app)))
    }

    fn census(&mut self, obj: Obj, marks: Marks) -> Step {
        self.task = Task::Census { obj, marks };
        Step::Do(Op::Load(Word::Allocated(obj)))
    }

    fn trace(&mut self, marks: Marks) -> Step {
        match marks.marked.minus(marks.traced).first() {
            Some(obj) => self.get(obj, Field::Zero, marks),
            None => self.look(AppId::FIRST, Then::Shades(marks)),
        }
    }

    fn get(&mut self, obj: Obj, field: Field, marks: Marks) -> Step {
        self.task = Task::Trace { obj, field, marks };
        Step::Do(Op::Get(obj, field))
    }

    fn shade_tag(&mut self, app: AppId, marks: Marks, found: Set) -> Step {
        self.task = Task::ShadeTag { app, marks, found };
        Step::Do(Op::Load(Word::Tag(app)))
    }

    fn shaded(&mut self, app: AppId, mut marks: Marks, found: Set) -> Step {
        if let Some(next) = app.next() {
            return self.shade_tag(next, marks, found);
        }
        if found.minus(marks.marked) == Set::default() {
            return self.sweep(marks.allocated.minus(marks.marked).without(Obj::ROOT));
        }
        marks.marked = marks.marked.union(found);
        self.trace(marks)
    }

    fn sweep(&mut self, rest: Set) -> Step {
        if let Some(obj) = rest.first() {
            self.task = Task::Unregister {
                obj,
                rest: rest.without(obj),
            };
            Step::Do(Op::Store(Word::Allocated(obj), 0))
        } else {
            self.task = Task::Idle;
            Step::Done(Answer::Nothing)
        }
    }

    pub(crate) fn resume(&mut self, reply: u32) -> Step {
        match self.task {
            Task::Idle => Step::Done(Answer::Nothing),
            Task::Announce => self.look(AppId::FIRST, Then::Roots),
            Task::Grace { app, wait, then } => {
                let busy = match wait {
                    Wait::Look => reply % 2 == 1,
                    Wait::Poll(seen) => reply == seen,
                    Wait::Pause(seen) => {
                        self.task = Task::Grace {
                            app,
                            wait: Wait::Poll(seen),
                            then,
                        };
                        return Step::Do(Op::Load(Word::Seq(app)));
                    }
                };
                if busy {
                    self.task = Task::Grace {
                        app,
                        wait: Wait::Pause(reply),
                        then,
                    };
                    Step::Do(Op::Pause)
                } else {
                    self.passed(app, then)
                }
            }
            Task::Roots { app, marked } => {
                let marked = marked.union(Set::from_word(reply));
                if let Some(next) = app.next() {
                    self.roots(next, marked)
                } else {
                    let marks = Marks {
                        allocated: Set::default(),
                        marked,
                        traced: Set::default(),
                    };
                    self.census(Obj::ROOT, marks)
                }
            }
            Task::Census { obj, mut marks } => {
                if reply != 0 {
                    marks.allocated = marks.allocated.with(obj);
                }
                match Obj::new(obj.number() + 1).filter(|n| n.number() <= u32::from(self.objects)) {
                    Some(next) => self.census(next, marks),
                    None => self.trace(marks),
                }
            }
            Task::Trace {
                obj,
                field,
                mut marks,
            } => {
                if let Some(child) = Obj::new(reply) {
                    marks.marked = marks.marked.with(child);
                }
                match field {
                    Field::Zero => self.get(obj, Field::One, marks),
                    Field::One => {
                        marks.traced = marks.traced.with(obj);
                        self.trace(marks)
                    }
                }
            }
            Task::ShadeTag { app, marks, found } => {
                if reply == self.epoch {
                    self.task = Task::ShadeMask { app, marks, found };
                    Step::Do(Op::Load(Word::Mask(app)))
                } else {
                    self.shaded(app, marks, found)
                }
            }
            Task::ShadeMask { app, marks, found } => {
                self.shaded(app, marks, found.union(Set::from_word(reply)))
            }
            Task::Unregister { obj, rest } => {
                self.task = Task::Free { rest };
                Step::Do(Op::Free(obj))
            }
            Task::Free { rest } => self.sweep(rest),
        }
    }
}
