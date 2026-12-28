const WRITER_BIT: u32 = 1;
const READER_BITS: u32 = 0b111_1110;
const QUEUE_SHIFT: u32 = 7;
const SLOT_WIDTH: u32 = 4;
const SLOT_WRITE: u32 = 0b1000;
const SLOT_THREAD: u32 = 0b0111;

pub const THREADS: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ThreadId {
    T1,
    T2,
    T3,
    T4,
    T5,
    T6,
}

impl ThreadId {
    pub const ALL: [Self; THREADS] = [Self::T1, Self::T2, Self::T3, Self::T4, Self::T5, Self::T6];

    pub fn number(self) -> u32 {
        match self {
            Self::T1 => 1,
            Self::T2 => 2,
            Self::T3 => 3,
            Self::T4 => 4,
            Self::T5 => 5,
            Self::T6 => 6,
        }
    }

    pub fn from_number(number: u32) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.number() == number)
    }

    fn reader_bit(self) -> u32 {
        1 << self.number()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    Read,
    Write,
}

impl Mode {
    pub fn conflicts(self, other: Self) -> bool {
        self == Self::Write || other == Self::Write
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Waiter {
    pub thread: ThreadId,
    pub mode: Mode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Readers(u32);

impl Readers {
    pub fn contains(self, thread: ThreadId) -> bool {
        self.0 & thread.reader_bit() != 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Holders {
    Free,
    Writer,
    Readers(Readers),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Queue([Option<Waiter>; THREADS]);

impl Queue {
    fn collect(waiters: impl IntoIterator<Item = Waiter>) -> Self {
        let mut waiters = waiters.into_iter();
        Self(std::array::from_fn(|_| waiters.next()))
    }

    pub fn waiters(self) -> impl Iterator<Item = Waiter> {
        self.0.into_iter().flatten()
    }

    pub fn contains(self, thread: ThreadId) -> bool {
        self.waiters().any(|w| w.thread == thread)
    }

    fn head(self) -> Option<Waiter> {
        self.waiters().next()
    }

    fn without(self, thread: ThreadId) -> Self {
        Self::collect(self.waiters().filter(|w| w.thread != thread))
    }

    fn with_last(self, waiter: Waiter) -> Self {
        Self::collect(self.without(waiter.thread).waiters().chain([waiter]))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Lock {
    pub holders: Holders,
    pub queue: Queue,
}

impl Lock {
    pub fn decode(word: u32) -> Self {
        let holders = if word & WRITER_BIT != 0 {
            Holders::Writer
        } else if word & READER_BITS != 0 {
            Holders::Readers(Readers(word & READER_BITS))
        } else {
            Holders::Free
        };
        let mut shift = QUEUE_SHIFT;
        let slots: [Option<Waiter>; THREADS] = std::array::from_fn(|_| {
            let slot = word >> shift;
            shift += SLOT_WIDTH;
            let mode = if slot & SLOT_WRITE == 0 {
                Mode::Read
            } else {
                Mode::Write
            };
            ThreadId::from_number(slot & SLOT_THREAD).map(|thread| Waiter { thread, mode })
        });
        Self {
            holders,
            queue: Queue::collect(slots.into_iter().flatten()),
        }
    }

    pub fn encode(self) -> u32 {
        let holders = match self.holders {
            Holders::Free => 0,
            Holders::Writer => WRITER_BIT,
            Holders::Readers(readers) => readers.0,
        };
        let mut shift = QUEUE_SHIFT;
        self.queue.waiters().fold(holders, |word, waiter| {
            let write = match waiter.mode {
                Mode::Read => 0,
                Mode::Write => SLOT_WRITE,
            };
            let slot = (waiter.thread.number() | write) << shift;
            shift += SLOT_WIDTH;
            word | slot
        })
    }

    #[must_use]
    pub fn promoted(mut self) -> Self {
        while let Some(head) = self.queue.head() {
            self.holders = match (self.holders, head.mode) {
                (Holders::Free, Mode::Write) => Holders::Writer,
                (Holders::Free, Mode::Read) => Holders::Readers(Readers(head.thread.reader_bit())),
                (Holders::Readers(readers), Mode::Read) => {
                    Holders::Readers(Readers(readers.0 | head.thread.reader_bit()))
                }
                (Holders::Readers(_), Mode::Write)
                | (Holders::Writer, Mode::Read | Mode::Write) => {
                    break;
                }
            };
            self.queue = self.queue.without(head.thread);
        }
        self
    }

    #[must_use]
    pub fn joined(self, waiter: Waiter) -> Self {
        Self {
            holders: self.holders,
            queue: self.queue.with_last(waiter),
        }
        .promoted()
    }

    #[must_use]
    pub fn left(self, thread: ThreadId) -> Self {
        Self {
            holders: self.holders,
            queue: self.queue.without(thread),
        }
        .promoted()
    }

    pub fn promoted_others(self, before: Self, me: ThreadId) -> bool {
        before
            .queue
            .waiters()
            .any(|w| w.thread != me && !self.queue.contains(w.thread))
    }
}

pub fn release_delta(thread: ThreadId, mode: Mode) -> u32 {
    let bit = match mode {
        Mode::Read => thread.reader_bit(),
        Mode::Write => WRITER_BIT,
    };
    bit.wrapping_neg()
}
