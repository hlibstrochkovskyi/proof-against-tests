#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ThreadId {
    One,
    Two,
    Three,
    Four,
    Five,
    Six,
}

impl ThreadId {
    pub const ALL: [Self; 6] = [
        Self::One,
        Self::Two,
        Self::Three,
        Self::Four,
        Self::Five,
        Self::Six,
    ];

    pub const fn number(self) -> u32 {
        match self {
            Self::One => 1,
            Self::Two => 2,
            Self::Three => 3,
            Self::Four => 4,
            Self::Five => 5,
            Self::Six => 6,
        }
    }

    pub fn from_number(number: u32) -> Option<Self> {
        Self::ALL.into_iter().find(|id| id.number() == number)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ThreadSet(u32);

impl ThreadSet {
    const fn bit(thread: ThreadId) -> u32 {
        1 << thread.number()
    }

    pub const fn contains(self, thread: ThreadId) -> bool {
        self.0 & Self::bit(thread) != 0
    }

    pub const fn with(self, thread: ThreadId) -> Self {
        Self(self.0 | Self::bit(thread))
    }

    pub const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    pub fn split_first(self) -> Option<(ThreadId, Self)> {
        let first = ThreadId::ALL.into_iter().find(|&id| self.contains(id))?;
        Some((first, Self(self.0 & !Self::bit(first))))
    }
}
