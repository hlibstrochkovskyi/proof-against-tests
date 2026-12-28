use crate::memory::THREADS;

const VALUE_BITS: u32 = 20;
const VALUE_MASK: u32 = (1 << VALUE_BITS) - 1;
const SEQ_BITS: u32 = 6;
const SEQ_MASK: u32 = (1 << SEQ_BITS) - 1;
const POSITION_BITS: u32 = 8;
const POSITION_MASK: u32 = (1 << POSITION_BITS) - 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThreadId(u32);

impl ThreadId {
    pub fn new(raw: u32) -> Option<Self> {
        (raw < THREADS).then_some(Self(raw))
    }

    pub fn raw(self) -> u32 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seq(u32);

impl Seq {
    pub fn new(raw: u32) -> Option<Self> {
        (1..=SEQ_MASK).contains(&raw).then_some(Self(raw))
    }

    pub fn raw(self) -> u32 {
        self.0
    }

    pub fn after(count: u32) -> Option<Self> {
        Self::new(count.checked_add(1)?)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Value(u32);

impl Value {
    pub fn new(raw: u32) -> Option<Self> {
        (1..=1_000_000).contains(&raw).then_some(Self(raw))
    }

    pub fn raw(self) -> u32 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tag {
    thread: ThreadId,
    seq: Seq,
}

impl Tag {
    pub fn new(thread: ThreadId, seq: Seq) -> Self {
        Self { thread, seq }
    }

    fn code(self) -> u32 {
        (self.thread.0 << SEQ_BITS) | self.seq.0
    }

    fn from_code(code: u32) -> Option<Self> {
        Some(Self {
            thread: ThreadId::new(code >> SEQ_BITS)?,
            seq: Seq::new(code & SEQ_MASK)?,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Empty,
    Full { tag: Tag, value: Value },
}

impl Slot {
    pub fn encode(self) -> u32 {
        match self {
            Self::Empty => 0,
            Self::Full { tag, value } => (tag.code() << VALUE_BITS) | value.0,
        }
    }

    pub fn decode(word: u32) -> Option<Self> {
        if word == 0 {
            return Some(Self::Empty);
        }
        Some(Self::Full {
            tag: Tag::from_code(word >> VALUE_BITS)?,
            value: Value::new(word & VALUE_MASK)?,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Claim {
    Free,
    Taken(Tag),
}

impl Claim {
    pub fn encode(self) -> u32 {
        match self {
            Self::Free => 0,
            Self::Taken(tag) => tag.code(),
        }
    }

    pub fn decode(word: u32) -> Option<Self> {
        if word == 0 {
            return Some(Self::Free);
        }
        Some(Self::Taken(Tag::from_code(word)?))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Put,
    Take,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intent {
    Idle,
    Pending { seq: Seq, kind: Kind, position: u32 },
}

impl Intent {
    pub fn encode(self) -> u32 {
        match self {
            Self::Idle => 0,
            Self::Pending {
                seq,
                kind,
                position,
            } => {
                let bit = match kind {
                    Kind::Put => 0,
                    Kind::Take => 1,
                };
                (seq.0 << (POSITION_BITS + 1)) | (bit << POSITION_BITS) | position
            }
        }
    }

    pub fn decode(word: u32) -> Option<Self> {
        if word == 0 {
            return Some(Self::Idle);
        }
        let kind = if (word >> POSITION_BITS) & 1 == 0 {
            Kind::Put
        } else {
            Kind::Take
        };
        Some(Self::Pending {
            seq: Seq::new(word >> (POSITION_BITS + 1))?,
            kind,
            position: word & POSITION_MASK,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Done {
    pub count: u32,
    pub last: u32,
}

impl Done {
    pub fn encode(self) -> u32 {
        (self.count << VALUE_BITS) | self.last
    }

    pub fn decode(word: u32) -> Self {
        Self {
            count: word >> VALUE_BITS,
            last: word & VALUE_MASK,
        }
    }
}
