#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Id {
    T1,
    T2,
    T3,
    T4,
    T5,
    T6,
}

impl Id {
    pub const ALL: [Id; 6] = [Id::T1, Id::T2, Id::T3, Id::T4, Id::T5, Id::T6];

    fn code(self) -> u32 {
        match self {
            Id::T1 => 1,
            Id::T2 => 2,
            Id::T3 => 3,
            Id::T4 => 4,
            Id::T5 => 5,
            Id::T6 => 6,
        }
    }

    pub fn from_code(code: u32) -> Option<Id> {
        Id::ALL.into_iter().find(|id| id.code() == code)
    }

    fn bit(self) -> u32 {
        1 << (self.code() - 1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Readers(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Holders {
    Free,
    Readers(Readers),
    Writer(Id),
}

impl Holders {
    pub fn contains(self, id: Id) -> bool {
        match self {
            Holders::Free => false,
            Holders::Readers(Readers(set)) => set & id.bit() != 0,
            Holders::Writer(writer) => writer == id,
        }
    }

    #[must_use]
    pub fn with_reader(self, id: Id) -> Holders {
        match self {
            Holders::Free => Holders::Readers(Readers(id.bit())),
            Holders::Readers(Readers(set)) => Holders::Readers(Readers(set | id.bit())),
            Holders::Writer(writer) => Holders::Writer(writer),
        }
    }

    #[must_use]
    pub fn without(self, id: Id) -> Holders {
        match self {
            Holders::Free => Holders::Free,
            Holders::Readers(Readers(set)) => match set & !id.bit() {
                0 => Holders::Free,
                rest => Holders::Readers(Readers(rest)),
            },
            Holders::Writer(writer) if writer == id => Holders::Free,
            Holders::Writer(writer) => Holders::Writer(writer),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Waiter {
    pub id: Id,
    pub mode: Mode,
}

const SLOT_BITS_STEP: usize = 4;
const SLOT_MASK: u32 = 0b1111;
const ID_MASK: u32 = 0b0111;
const WRITE_SLOT: u32 = 0b1000;
const HOLDER_SHIFT: u32 = 24;
const HOLDER_MASK: u32 = 0b11_1111;
const WRITER_FLAG: u32 = 1 << 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Queue([Option<Waiter>; 6]);

impl Queue {
    pub fn front(&self) -> Option<Waiter> {
        let [front, ..] = self.0;
        front
    }

    pub fn is_empty(&self) -> bool {
        self.front().is_none()
    }

    pub fn push(&mut self, waiter: Waiter) {
        if let Some(slot) = self.0.iter_mut().find(|slot| slot.is_none()) {
            *slot = Some(waiter);
        }
    }

    pub fn remove(&mut self, id: Id) {
        let mut kept = [None; 6];
        let others = self.0.into_iter().flatten().filter(|w| w.id != id);
        for (slot, waiter) in kept.iter_mut().zip(others) {
            *slot = Some(waiter);
        }
        self.0 = kept;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct State {
    pub holders: Holders,
    pub queue: Queue,
}

impl State {
    pub fn decode(word: u32) -> State {
        let mut queue = Queue([None; 6]);
        for (slot, shift) in queue.0.iter_mut().zip((0..).step_by(SLOT_BITS_STEP)) {
            let bits = (word >> shift) & SLOT_MASK;
            let mode = if bits & WRITE_SLOT == 0 {
                Mode::Read
            } else {
                Mode::Write
            };
            *slot = Id::from_code(bits & ID_MASK).map(|id| Waiter { id, mode });
        }
        let set = (word >> HOLDER_SHIFT) & HOLDER_MASK;
        let holders = if set == 0 {
            Holders::Free
        } else if word & WRITER_FLAG == 0 {
            Holders::Readers(Readers(set))
        } else {
            Id::from_code(set.trailing_zeros() + 1).map_or(Holders::Free, Holders::Writer)
        };
        State { holders, queue }
    }

    pub fn encode(self) -> u32 {
        let holders = match self.holders {
            Holders::Free => 0,
            Holders::Readers(Readers(set)) => set << HOLDER_SHIFT,
            Holders::Writer(id) => (id.bit() << HOLDER_SHIFT) | WRITER_FLAG,
        };
        let slots = self.queue.0.into_iter().flatten();
        slots
            .zip((0..).step_by(SLOT_BITS_STEP))
            .fold(holders, |word, (waiter, shift)| {
                let write = match waiter.mode {
                    Mode::Read => 0,
                    Mode::Write => WRITE_SLOT,
                };
                word | ((waiter.id.code() | write) << shift)
            })
    }

    pub fn admit(&mut self) {
        while let Some(Waiter { id, mode }) = self.queue.front() {
            self.holders = match (mode, self.holders) {
                (Mode::Read, Holders::Free | Holders::Readers(_)) => self.holders.with_reader(id),
                (Mode::Write, Holders::Free) => Holders::Writer(id),
                (Mode::Read, Holders::Writer(_))
                | (Mode::Write, Holders::Readers(_) | Holders::Writer(_)) => break,
            };
            self.queue.remove(id);
        }
    }

    pub fn granted_since(&self, before: &State) -> bool {
        Id::ALL
            .into_iter()
            .any(|id| self.holders.contains(id) && !before.holders.contains(id))
    }
}
