use crate::thread::{ThreadId, ThreadSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Entry {
    pub thread: ThreadId,
    pub mode: Mode,
}

impl Entry {
    const BITS: u32 = 4;
    const MASK: u32 = 0b1111;

    const fn encode(self) -> u32 {
        let mode = match self.mode {
            Mode::Read => 0,
            Mode::Write => 1,
        };
        self.thread.number() << 1 | mode
    }

    fn decode(bits: u32) -> Option<Self> {
        let mode = if bits & 1 == 0 {
            Mode::Read
        } else {
            Mode::Write
        };
        ThreadId::from_number(bits >> 1).map(|thread| Self { thread, mode })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Queue(u32);

impl Queue {
    const SHIFTS: [u32; 6] = [
        0,
        Entry::BITS,
        2 * Entry::BITS,
        3 * Entry::BITS,
        4 * Entry::BITS,
        5 * Entry::BITS,
    ];

    pub const fn from_word(word: u32) -> Self {
        Self(word)
    }

    pub const fn word(self) -> u32 {
        self.0
    }

    fn entries(self) -> impl Iterator<Item = Entry> {
        Self::SHIFTS
            .into_iter()
            .map_while(move |shift| Entry::decode(self.0 >> shift & Entry::MASK))
    }

    fn collect(entries: impl Iterator<Item = Entry>) -> Self {
        Self(
            entries
                .zip(Self::SHIFTS)
                .fold(0, |word, (entry, shift)| word | entry.encode() << shift),
        )
    }

    pub fn joined_by(self, entry: Entry) -> Self {
        Self::collect(self.entries().chain([entry]))
    }

    pub fn left_by(self, thread: ThreadId) -> Self {
        Self::collect(self.entries().filter(|entry| entry.thread != thread))
    }

    pub fn owners(self) -> ThreadSet {
        let mut owners = ThreadSet::default();
        for (position, entry) in self.entries().enumerate() {
            match entry.mode {
                Mode::Read => owners = owners.with(entry.thread),
                Mode::Write if position == 0 => return owners.with(entry.thread),
                Mode::Write => return owners,
            }
        }
        owners
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(thread: ThreadId, mode: Mode) -> Entry {
        Entry { thread, mode }
    }

    #[test]
    fn six_entries_keep_their_order_and_fit_in_a_word() {
        let all = ThreadId::ALL.map(|thread| entry(thread, Mode::Write));
        let queue = all.into_iter().fold(Queue::default(), Queue::joined_by);
        assert_eq!(queue.entries().collect::<Vec<_>>(), all);
        let shorter = queue.left_by(ThreadId::Three);
        assert_eq!(shorter.entries().count(), 5);
        assert!(shorter.entries().all(|e| e.thread != ThreadId::Three));
    }

    #[test]
    fn owners_are_the_leading_readers_or_the_first_writer() {
        let queue = Queue::default()
            .joined_by(entry(ThreadId::Four, Mode::Read))
            .joined_by(entry(ThreadId::One, Mode::Read))
            .joined_by(entry(ThreadId::Two, Mode::Write))
            .joined_by(entry(ThreadId::Three, Mode::Read));
        let readers = ThreadSet::default()
            .with(ThreadId::One)
            .with(ThreadId::Four);
        assert_eq!(queue.owners(), readers);
        let writer_first = queue.left_by(ThreadId::Four).left_by(ThreadId::One);
        assert_eq!(
            writer_first.owners(),
            ThreadSet::default().with(ThreadId::Two)
        );
    }
}
