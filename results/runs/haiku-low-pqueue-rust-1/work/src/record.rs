use std::collections::VecDeque;

const PRESENT: u32 = 1 << 31;
const PUT: u32 = 1 << 30;
const THREAD_SHIFT: u32 = 27;
const THREAD_MASK: u32 = 0b111 << THREAD_SHIFT;
const SEQ_SHIFT: u32 = 21;
const SEQ_MASK: u32 = 0b11_1111 << SEQ_SHIFT;
const VALUE_MASK: u32 = (1 << 20) - 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThreadId(u32);

impl ThreadId {
    pub fn new(index: u32) -> Option<Self> {
        (index < 8).then_some(Self(index))
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seq(u32);

impl Seq {
    pub fn new(number: u32) -> Option<Self> {
        (1..=63).contains(&number).then_some(Self(number))
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Value(u32);

impl Value {
    pub fn new(number: u32) -> Option<Self> {
        (1..=1_000_000).contains(&number).then_some(Self(number))
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Put(Value),
    Take,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record {
    pub thread: ThreadId,
    pub seq: Seq,
    pub op: Op,
}

impl Record {
    pub fn encode(self) -> u32 {
        let (kind, value) = match self.op {
            Op::Put(value) => (PUT, value.get()),
            Op::Take => (0, 0),
        };
        PRESENT | kind | (self.thread.get() << THREAD_SHIFT) | (self.seq.get() << SEQ_SHIFT) | value
    }

    pub fn decode(bits: u32) -> Option<Self> {
        if bits & PRESENT == 0 {
            return None;
        }
        let thread = ThreadId::new((bits & THREAD_MASK) >> THREAD_SHIFT)?;
        let seq = Seq::new((bits & SEQ_MASK) >> SEQ_SHIFT)?;
        let op = if bits & PUT == 0 {
            Op::Take
        } else {
            Op::Put(Value::new(bits & VALUE_MASK)?)
        };
        Some(Self { thread, seq, op })
    }
}

#[derive(Debug, Default)]
pub struct Queue {
    items: VecDeque<u32>,
}

impl Queue {
    pub fn apply(&mut self, op: Op) -> u32 {
        match op {
            Op::Put(value) => {
                self.items.push_back(value.get());
                0
            }
            Op::Take => self.items.pop_front().unwrap_or(0),
        }
    }
}
