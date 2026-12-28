use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Object(u8);

impl Object {
    pub const ROOT: Self = Self(1);
    const LAST: u8 = 16;

    pub fn from_number(number: u32) -> Option<Self> {
        u8::try_from(number)
            .ok()
            .filter(|id| (1..=Self::LAST).contains(id))
            .map(Self)
    }

    fn mask(self) -> u16 {
        1 << (self.0 - 1)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Objects(u16);

impl Objects {
    pub fn only(object: Object) -> Self {
        Self(object.mask())
    }

    pub fn from_word(word: u32) -> Self {
        let [low, high, _, _] = word.to_le_bytes();
        Self(u16::from_le_bytes([low, high]))
    }

    pub fn word(self) -> u32 {
        u32::from(self.0)
    }

    #[must_use]
    pub fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[must_use]
    pub fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    pub fn first(self) -> Option<Object> {
        Object::from_number(self.0.trailing_zeros() + 1)
    }
}

impl From<Option<Object>> for Objects {
    fn from(value: Option<Object>) -> Self {
        value.map_or_else(Self::default, Self::only)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Field {
    Zero,
    One,
}

impl Field {
    fn from_number(number: u32) -> Option<Self> {
        match number {
            0 => Some(Self::Zero),
            1 => Some(Self::One),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Epoch(u16);

impl Epoch {
    pub const START: Self = Self(0);

    #[must_use]
    pub fn next(self) -> Self {
        Self(self.0.wrapping_add(1))
    }

    pub fn word(self) -> u32 {
        u32::from(self.0)
    }

    pub fn from_word(word: u32) -> Self {
        let [low, high, _, _] = word.to_le_bytes();
        Self(u16::from_le_bytes([low, high]))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Shade {
    pub epoch: Epoch,
    pub objects: Objects,
}

impl Shade {
    pub fn word(self) -> u32 {
        (self.epoch.word() << 16) | self.objects.word()
    }

    pub fn from_word(word: u32) -> Self {
        Self {
            epoch: Epoch::from_word(word >> 16),
            objects: Objects::from_word(word),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Activity(u32);

impl Activity {
    #[must_use]
    pub fn toggled(self) -> Self {
        Self(self.0.wrapping_add(1))
    }

    #[must_use]
    pub fn rested(self) -> Self {
        self.toggled().toggled()
    }

    pub fn has_finished_a_request_since(self, earlier: Self) -> bool {
        let changes = self.0.wrapping_sub(earlier.0);
        changes >= if earlier.is_busy() { 1 } else { 2 }
    }

    pub fn is_busy(self) -> bool {
        self.0 % 2 == 1
    }

    pub fn word(self) -> u32 {
        self.0
    }

    pub fn from_word(word: u32) -> Self {
        Self(word)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Slot(u8);

impl Slot {
    pub const FIRST: Self = Self(0);
    const LAST: u8 = 4;

    fn from_number(number: u32) -> Option<Self> {
        u8::try_from(number)
            .ok()
            .filter(|&slot| slot <= Self::LAST)
            .map(Self)
    }

    pub fn next_up_to(self, last: Self) -> Option<Self> {
        (self.0 < last.0).then(|| Self(self.0 + 1))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Word {
    Epoch,
    Allocated,
    Activity(Slot),
    Held(Slot),
    Shade(Slot),
}

impl fmt::Display for Word {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let index = match self {
            Self::Epoch => 0,
            Self::Allocated => 1,
            Self::Activity(slot) => 8 + slot.0,
            Self::Held(slot) => 16 + slot.0,
            Self::Shade(slot) => 24 + slot.0,
        };
        write!(out, "{index}")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AppRequest {
    Read(Object, Field),
    Write(Object, Field, Option<Object>),
    New,
    Drop(Object),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Input {
    BecomeApp(Slot),
    BecomeCollector { last: Slot },
    App(AppRequest),
    Rest,
    Collect,
    Ok,
    Number(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Value(pub Option<Object>);

impl Value {
    pub fn from_number(number: u32) -> Option<Self> {
        match number {
            0 => Some(Self(None)),
            _ => Object::from_number(number).map(|object| Self(Some(object))),
        }
    }
}

impl Input {
    pub fn parse(line: &str) -> Option<Self> {
        let mut tokens = line.split_whitespace();
        let head = tokens.next()?;
        let numbers = tokens
            .map(|token| token.parse().ok())
            .collect::<Option<Vec<u32>>>()?;
        match (head, numbers.as_slice()) {
            ("app", &[slot, _, _]) => Slot::from_number(slot).map(Self::BecomeApp),
            ("collector", &[apps, _]) => {
                Slot::from_number(apps).map(|last| Self::BecomeCollector { last })
            }
            ("read", &[object, field]) => Some(Self::App(AppRequest::Read(
                Object::from_number(object)?,
                Field::from_number(field)?,
            ))),
            ("write", &[object, field, new]) => Some(Self::App(AppRequest::Write(
                Object::from_number(object)?,
                Field::from_number(field)?,
                Value::from_number(new)?.0,
            ))),
            ("new", []) => Some(Self::App(AppRequest::New)),
            ("drop", &[object]) => {
                Object::from_number(object).map(|object| Self::App(AppRequest::Drop(object)))
            }
            ("rest", []) => Some(Self::Rest),
            ("collect", []) => Some(Self::Collect),
            ("ok", []) => Some(Self::Ok),
            (number, []) => number.parse().ok().map(Self::Number),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Answer {
    Plain,
    Value(Option<Object>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Output {
    Load(Word),
    Store(Word, u32),
    Add(Word, u32),
    Get(Object, Field),
    Put(Object, Field, Option<Object>),
    Take,
    Free(Object),
    Pause,
    Done(Answer),
}

impl fmt::Display for Object {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "{}", self.0)
    }
}

impl fmt::Display for Field {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::Zero => "0",
            Self::One => "1",
        })
    }
}

fn number(value: Option<Object>) -> u8 {
    value.map_or(0, |object| object.0)
}

impl fmt::Display for Output {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Load(word) => write!(out, "load {word}"),
            Self::Store(word, new) => write!(out, "store {word} {new}"),
            Self::Add(word, delta) => write!(out, "add {word} {delta}"),
            Self::Get(object, field) => write!(out, "get {object} {field}"),
            Self::Put(object, field, new) => {
                write!(out, "put {object} {field} {}", number(new))
            }
            Self::Take => out.write_str("take"),
            Self::Free(object) => write!(out, "free {object}"),
            Self::Pause => out.write_str("pause"),
            Self::Done(Answer::Plain) => out.write_str("done"),
            Self::Done(Answer::Value(value)) => write!(out, "done {}", number(value)),
        }
    }
}
