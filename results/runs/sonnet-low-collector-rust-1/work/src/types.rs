use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Obj(u8);

impl Obj {
    pub const ROOT: Obj = Obj(1);
    pub const MAX: u8 = 16;

    pub fn new(number: u32) -> Option<Obj> {
        u8::try_from(number)
            .ok()
            .filter(|n| (1..=Self::MAX).contains(n))
            .map(Obj)
    }

    pub fn number(self) -> u32 {
        u32::from(self.0)
    }

    pub fn all(count: u8) -> impl Iterator<Item = Obj> {
        (1..=count.min(Self::MAX)).map(Obj)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Set(u16);

impl Set {
    fn bit(obj: Obj) -> u16 {
        1 << (obj.0 - 1)
    }

    pub(crate) fn from_word(word: u32) -> Set {
        Set(u16::try_from(word & u32::from(u16::MAX)).unwrap_or(u16::MAX))
    }

    pub(crate) fn word(self) -> u32 {
        u32::from(self.0)
    }

    pub(crate) fn contains(self, obj: Obj) -> bool {
        self.0 & Self::bit(obj) != 0
    }

    #[must_use]
    pub(crate) fn with(self, obj: Obj) -> Set {
        Set(self.0 | Self::bit(obj))
    }

    #[must_use]
    pub(crate) fn without(self, obj: Obj) -> Set {
        Set(self.0 & !Self::bit(obj))
    }

    #[must_use]
    pub(crate) fn union(self, other: Set) -> Set {
        Set(self.0 | other.0)
    }

    #[must_use]
    pub(crate) fn minus(self, other: Set) -> Set {
        Set(self.0 & !other.0)
    }

    pub(crate) fn first(self) -> Option<Obj> {
        Obj::all(Obj::MAX).find(|&obj| self.contains(obj))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AppId(u8);

impl AppId {
    pub const FIRST: AppId = AppId(0);
    const LAST: u8 = 4;

    pub fn new(number: u32) -> Option<AppId> {
        u8::try_from(number)
            .ok()
            .filter(|&n| n <= Self::LAST)
            .map(AppId)
    }

    pub(crate) fn next(self) -> Option<AppId> {
        AppId::new(u32::from(self.0) + 1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Word {
    Epoch,
    Seq(AppId),
    Held(AppId),
    Tag(AppId),
    Mask(AppId),
    Allocated(Obj),
}

impl Word {
    pub fn index(self) -> u32 {
        let of_app = |app: AppId, offset: u32| 1 + u32::from(app.0) * 4 + offset;
        match self {
            Word::Epoch => 0,
            Word::Seq(app) => of_app(app, 0),
            Word::Held(app) => of_app(app, 1),
            Word::Tag(app) => of_app(app, 2),
            Word::Mask(app) => of_app(app, 3),
            Word::Allocated(obj) => 32 + obj.number(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Field {
    Zero,
    One,
}

impl Field {
    fn number(self) -> u8 {
        match self {
            Field::Zero => 0,
            Field::One => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Op {
    Load(Word),
    Store(Word, u32),
    Get(Obj, Field),
    Put(Obj, Field, Option<Obj>),
    Take,
    Free(Obj),
    Pause,
}

impl fmt::Display for Op {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Op::Load(word) => write!(out, "load {}", word.index()),
            Op::Store(word, value) => write!(out, "store {} {value}", word.index()),
            Op::Get(obj, field) => write!(out, "get {} {}", obj.number(), field.number()),
            Op::Put(obj, field, value) => write!(
                out,
                "put {} {} {}",
                obj.number(),
                field.number(),
                value.map_or(0, Obj::number)
            ),
            Op::Take => out.write_str("take"),
            Op::Free(obj) => write!(out, "free {}", obj.number()),
            Op::Pause => out.write_str("pause"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Nothing,
    Reference(Option<Obj>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Do(Op),
    Done(Answer),
}
