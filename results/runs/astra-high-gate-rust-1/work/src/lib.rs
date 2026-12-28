use std::fmt::{self, Display};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Id {
    A,
    B,
    C,
    D,
    E,
    F,
}

impl Id {
    const ALL: [Self; 6] = [Self::A, Self::B, Self::C, Self::D, Self::E, Self::F];

    fn from_number(n: u32) -> Self {
        match n {
            1 => Self::A,
            2 => Self::B,
            3 => Self::C,
            4 => Self::D,
            5 => Self::E,
            _ => Self::F,
        }
    }

    fn number(self) -> u32 {
        match self {
            Self::A => 1,
            Self::B => 2,
            Self::C => 3,
            Self::D => 4,
            Self::E => 5,
            Self::F => 6,
        }
    }

    fn bit(self) -> u32 {
        1 << (self.number() - 1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Mode {
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Entry {
    id: Id,
    mode: Mode,
}

impl Entry {
    fn encode(self) -> u32 {
        self.id.number()
            | match self.mode {
                Mode::Read => 0,
                Mode::Write => 8,
            }
    }

    fn decode(value: u32) -> Self {
        Self {
            id: Id::from_number(value & 7),
            mode: if value & 8 == 0 {
                Mode::Read
            } else {
                Mode::Write
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Writer {
    Absent,
    Holding,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Word(u32);

#[derive(Clone, Copy, Debug, Default)]
struct Members(u32);

impl Members {
    fn contains(self, id: Id) -> bool {
        self.0 & id.bit() != 0
    }

    fn remove(&mut self, id: Id) {
        self.0 &= !id.bit();
    }
}

#[derive(Debug)]
struct Lock {
    arrivals: Members,
    writer: Writer,
    queue: Vec<Entry>,
}

impl Lock {
    const WRITER: u32 = 1 << 6;
    const QUEUE_SHIFT: u32 = 7;

    fn decode(Word(value): Word) -> Self {
        let mut packed = value >> Self::QUEUE_SHIFT;
        let mut queue = Vec::new();
        while packed != 0 {
            queue.push(Entry::decode(packed & 15));
            packed >>= 4;
        }
        Self {
            arrivals: Members(value & (Self::WRITER - 1)),
            writer: if value & Self::WRITER == 0 {
                Writer::Absent
            } else {
                Writer::Holding
            },
            queue,
        }
    }

    fn encode(&self) -> Word {
        let packed = self
            .queue
            .iter()
            .rev()
            .fold(0, |acc, item| (acc << 4) | item.encode());
        let writer = match self.writer {
            Writer::Holding => Self::WRITER,
            Writer::Absent => 0,
        };
        Word((packed << Self::QUEUE_SHIFT) | writer | self.arrivals.0)
    }

    fn has_writer(&self) -> bool {
        self.writer == Writer::Holding || self.queue.iter().any(|e| e.mode == Mode::Write)
    }

    fn capture_readers(&mut self) {
        for id in Id::ALL {
            if self.arrivals.contains(id) {
                self.queue.push(Entry {
                    id,
                    mode: Mode::Read,
                });
            }
        }
        self.arrivals = Members::default();
    }

    fn remove(&mut self, id: Id) {
        self.arrivals.remove(id);
        self.queue.retain(|e| e.id != id);
    }

    fn eligible(&self) -> Members {
        let mut group = Members::default();
        if self.writer == Writer::Absent {
            for entry in &self.queue {
                if entry.mode == Mode::Write {
                    if group.0 == 0 {
                        group = Members(entry.id.bit());
                    }
                    break;
                }
                group.0 |= entry.id.bit();
            }
        }
        group
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum End {
    Unlock,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Work {
    Acquire(Mode),
    Remove(End),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Commit {
    Write,
    Queued(Mode),
    Removed(End, Notification),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Notification {
    Quiet,
    Wake,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Phase {
    Idle,
    GaveUp,
    Holding(Mode),
    Arrive,
    ReleaseWriter,
    Load(Work),
    Compare(Word, Word, Commit),
    Wait(Mode, Word),
    Wake(End),
}

impl Phase {
    fn finish(end: End, notification: Notification) -> Self {
        match notification {
            Notification::Quiet => match end {
                End::Unlock => Self::Idle,
                End::Cancel => Self::GaveUp,
            },
            Notification::Wake => Self::Wake(end),
        }
    }

    fn acquire(id: Id, mode: Mode, word: Word) -> Self {
        let mut lock = Lock::decode(word);
        let me = Entry { id, mode };
        if mode == Mode::Read && (!lock.has_writer() || lock.eligible().contains(id)) {
            return Self::Holding(mode);
        }
        if mode == Mode::Write && !lock.has_writer() {
            lock.capture_readers();
        }
        if mode == Mode::Write
            && lock.writer == Writer::Absent
            && lock.queue.first().is_none_or(|head| *head == me)
        {
            lock.remove(id);
            lock.writer = Writer::Holding;
            return Self::Compare(word, lock.encode(), Commit::Write);
        }
        if lock.queue.contains(&me) {
            return Self::Wait(mode, word);
        }
        lock.arrivals.remove(id);
        lock.queue.push(me);
        Self::Compare(word, lock.encode(), Commit::Queued(mode))
    }

    fn remove(id: Id, end: End, word: Word) -> Self {
        let mut after = Lock::decode(word);
        let before = after.eligible();
        after.remove(id);
        let notification = if after.eligible().0 & !before.0 != 0 {
            Notification::Wake
        } else {
            Notification::Quiet
        };
        Self::Compare(word, after.encode(), Commit::Removed(end, notification))
    }

    fn retry(id: Id, task: Work, word: Word) -> Self {
        match task {
            Work::Acquire(mode) => Self::acquire(id, mode, word),
            Work::Remove(end) => Self::remove(id, end, word),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Input {
    Read,
    Write,
    Unlock,
    Cancel,
    Retry,
    Seen(Word),
}

impl Input {
    fn parse(line: &str) -> Self {
        match line {
            "lock_read" => Self::Read,
            "lock_write" => Self::Write,
            "unlock" => Self::Unlock,
            "cancel" => Self::Cancel,
            "woke" | "stale" => Self::Retry,
            n => Self::Seen(Word(n.parse().unwrap_or_default())),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Thread {
    id: Id,
    phase: Phase,
}

impl Thread {
    fn advance(self, input: Input) -> Phase {
        let id = self.id;
        match (self.phase, input) {
            (Phase::Idle | Phase::GaveUp, Input::Read) => Phase::Arrive,
            (Phase::Idle | Phase::GaveUp, Input::Write) => Phase::Load(Work::Acquire(Mode::Write)),
            (Phase::Holding(Mode::Read), Input::Unlock) => Phase::Load(Work::Remove(End::Unlock)),
            (Phase::Holding(Mode::Write), Input::Unlock) => Phase::ReleaseWriter,
            (Phase::Arrive, Input::Seen(Word(old))) => {
                Phase::acquire(id, Mode::Read, Word(old | id.bit()))
            }
            (Phase::ReleaseWriter, Input::Seen(old)) => {
                if Lock::decode(old).queue.is_empty() {
                    Phase::Idle
                } else {
                    Phase::Wake(End::Unlock)
                }
            }
            (Phase::Wait(_, _), Input::Cancel) => Phase::Load(Work::Remove(End::Cancel)),
            (Phase::Wait(mode, _), Input::Retry) => Phase::Load(Work::Acquire(mode)),
            (Phase::Load(task), Input::Seen(word)) => Phase::retry(id, task, word),
            (Phase::Compare(expected, next, commit), Input::Seen(seen)) if expected == seen => {
                match commit {
                    Commit::Write => Phase::Holding(Mode::Write),
                    Commit::Queued(mode) => Phase::Wait(mode, next),
                    Commit::Removed(end, notification) => Phase::finish(end, notification),
                }
            }
            (Phase::Compare(_, _, commit), Input::Seen(seen)) => {
                let task = match commit {
                    Commit::Write => Work::Acquire(Mode::Write),
                    Commit::Queued(mode) => Work::Acquire(mode),
                    Commit::Removed(end, _) => Work::Remove(end),
                };
                Phase::retry(id, task, seen)
            }
            (Phase::Wake(end), Input::Seen(_)) => Phase::finish(end, Notification::Quiet),
            _ => self.phase,
        }
    }
}

impl Display for Thread {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.phase {
            Phase::GaveUp => out.write_str("gave_up"),
            Phase::Idle | Phase::Holding(_) => out.write_str("done"),
            Phase::Arrive => write!(out, "add 0 {}", self.id.bit()),
            Phase::ReleaseWriter => write!(out, "add 0 {}", Lock::WRITER.wrapping_neg()),
            Phase::Load(_) => out.write_str("load 0"),
            Phase::Compare(Word(old), Word(new), _) => write!(out, "cas 0 {old} {new}"),
            Phase::Wait(_, Word(value)) => write!(out, "wait 0 {value}"),
            Phase::Wake(_) => out.write_str("wake 0 6"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Machine {
    thread: Option<Thread>,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        if let Some(thread) = self.thread.as_mut() {
            thread.phase = thread.advance(Input::parse(line));
            thread.to_string()
        } else {
            let n = line
                .strip_prefix("thread ")
                .and_then(|s| s.parse().ok())
                .unwrap_or(1);
            self.thread = Some(Thread {
                id: Id::from_number(n),
                phase: Phase::Idle,
            });
            "done".to_owned()
        }
    }
}
