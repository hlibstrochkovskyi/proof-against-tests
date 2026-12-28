use std::fmt;

const MOST_OBJECTS: u32 = 16;
const LAST_SLOT: u32 = 4;
const SHADE_BASE: u32 = 16;
const BORN_BASE: u32 = 48;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Obj(u32);

impl Obj {
    pub const ROOT: Self = Self(1);

    pub fn new(number: u32) -> Option<Self> {
        (1..=MOST_OBJECTS).contains(&number).then_some(Self(number))
    }

    fn bit(self) -> u32 {
        1 << (self.0 - 1)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ObjSet(u32);

impl ObjSet {
    pub const EMPTY: Self = Self(0);
    pub const ROOT: Self = Self(1);

    pub fn from_bits(bits: u32) -> Self {
        Self(bits & ((1 << MOST_OBJECTS) - 1))
    }

    pub fn bits(self) -> u32 {
        self.0
    }

    pub fn up_to(last: Obj) -> Self {
        Self((last.bit() << 1) - 1)
    }

    #[must_use]
    pub fn with(self, object: Obj) -> Self {
        Self(self.0 | object.bit())
    }

    #[must_use]
    pub fn without(self, object: Obj) -> Self {
        Self(self.0 & !object.bit())
    }

    #[must_use]
    pub fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[must_use]
    pub fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    #[must_use]
    pub fn minus(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    pub fn first(self) -> Option<Obj> {
        Obj::new(self.0.trailing_zeros() + 1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Field {
    Left,
    Right,
}

impl Field {
    fn parse(token: &str) -> Option<Self> {
        match token {
            "0" => Some(Self::Left),
            "1" => Some(Self::Right),
            _ => None,
        }
    }

    fn number(self) -> u32 {
        match self {
            Self::Left => 0,
            Self::Right => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Slot(u32);

impl Slot {
    pub const FIRST: Self = Self(0);

    fn new(number: u32) -> Option<Self> {
        (number <= LAST_SLOT).then_some(Self(number))
    }

    pub fn next(self) -> Option<Self> {
        Self::new(self.0 + 1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Hold {
    turn: u16,
    pub held: ObjSet,
}

impl Hold {
    pub const START: Self = Self {
        turn: 0,
        held: ObjSet::ROOT,
    };

    pub fn flip(&mut self) {
        self.turn = self.turn.wrapping_add(1);
    }

    pub fn is_reading(self) -> bool {
        self.turn % 2 == 1
    }

    pub fn same_read(self, other: Self) -> bool {
        self.turn == other.turn
    }

    pub fn encode(self) -> u32 {
        (u32::from(self.turn) << 16) | self.held.bits()
    }

    pub fn decode(word: u32) -> Self {
        let [a, b, _, _] = word.to_be_bytes();
        Self {
            turn: u16::from_be_bytes([a, b]),
            held: ObjSet::from_bits(word),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Word {
    Hold(Slot),
    Shade(Obj),
    Born(Obj),
}

impl Word {
    fn index(self) -> u32 {
        match self {
            Self::Hold(slot) => slot.0,
            Self::Shade(object) => SHADE_BASE + object.0,
            Self::Born(object) => BORN_BASE + object.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Op {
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
            Self::Load(word) => write!(out, "load {}", word.index()),
            Self::Store(word, value) => write!(out, "store {} {value}", word.index()),
            Self::Get(object, field) => write!(out, "get {} {}", object.0, field.number()),
            Self::Put(object, field, value) => write!(
                out,
                "put {} {} {}",
                object.0,
                field.number(),
                value.map_or(0, |v| v.0)
            ),
            Self::Take => out.write_str("take"),
            Self::Free(object) => write!(out, "free {}", object.0),
            Self::Pause => out.write_str("pause"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Done,
    Value(Option<Obj>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    Do(Op),
    Done(Answer),
}

impl fmt::Display for Next {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Do(op) => op.fmt(out),
            Self::Done(Answer::Done) => out.write_str("done"),
            Self::Done(Answer::Value(value)) => write!(out, "done {}", value.map_or(0, |v| v.0)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    Ok,
    Number(u32),
}

impl Reply {
    pub fn parse(line: &str) -> Self {
        line.parse().map_or(Self::Ok, Self::Number)
    }

    pub fn number(self) -> u32 {
        match self {
            Self::Ok => 0,
            Self::Number(number) => number,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    App(Slot),
    Collector(Obj),
    Read(Obj, Field),
    Write(Obj, Field, Option<Obj>),
    New,
    Drop(Obj),
    Rest,
    Collect,
}

impl Request {
    pub fn parse(line: &str) -> Option<Self> {
        let mut tokens = line.split(' ');
        let name = tokens.next()?;
        let mut token = || tokens.next();
        let number = |token: Option<&str>| token?.parse::<u32>().ok();
        let object = |token: Option<&str>| Obj::new(number(token)?);
        Some(match name {
            "app" => Self::App(Slot::new(number(token())?)?),
            "collector" => {
                number(token())?;
                Self::Collector(object(token())?)
            }
            "read" => Self::Read(object(token())?, Field::parse(token()?)?),
            "write" => {
                let target = object(token())?;
                let field = Field::parse(token()?)?;
                Self::Write(target, field, Obj::new(number(token())?))
            }
            "new" => Self::New,
            "drop" => Self::Drop(object(token())?),
            "rest" => Self::Rest,
            "collect" => Self::Collect,
            _ => return None,
        })
    }
}
