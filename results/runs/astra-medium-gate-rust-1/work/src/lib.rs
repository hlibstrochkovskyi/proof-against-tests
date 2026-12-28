const READER: u32 = 1 << 24;
const QUEUE: u32 = READER - 1;
const WRITE: u32 = 8;
const WRITERS: u32 = 0x88_8888;
const WAKE: &str = "wake 0 6";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Id(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Mode {
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct State(u32);

impl State {
    fn has_writer(self) -> bool {
        self.0 & WRITERS != 0
    }

    fn has_queue(self) -> bool {
        self.0 & QUEUE != 0
    }

    fn append(self, id: Id, mode: Mode) -> Self {
        let used = 32 - (self.0 & QUEUE).leading_zeros();
        let slot = used.div_ceil(4) * 4;
        let entry = match mode {
            Mode::Read => id.0,
            Mode::Write => id.0 | WRITE,
        };
        Self(self.0 | (entry << slot))
    }

    fn position(self, id: Id) -> u32 {
        (0..24)
            .step_by(4)
            .find(|shift| (self.0 >> shift) & 7 == id.0)
            .unwrap_or(24)
    }

    fn remove(self, id: Id) -> Self {
        let shift = self.position(id);
        let before = (1 << shift) - 1;
        let later = ((self.0 & QUEUE) >> 4) & !before;
        Self((self.0 & (!QUEUE | before)) | later)
    }

    fn admitted(self, id: Id, mode: Mode) -> bool {
        let shift = self.position(id);
        match mode {
            Mode::Read => self.0 & ((1 << shift) - 1) & WRITERS == 0,
            Mode::Write => shift == 0 && self.0 < READER,
        }
    }

    fn writer_at_front(self) -> bool {
        self.0 & WRITE != 0 && self.0 < READER
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Removal {
    Cancel,
    Release,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Edit {
    QueueWriter,
    TransferReader,
    Remove(Removal),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Phase {
    Idle,
    CountReader,
    HeldCounted,
    DropReader,
    HeldQueued(Mode),
    Downgrade,
    Load(Edit),
    Compare(Edit, State, State),
    Waiting(Mode),
    Inspect(Mode),
    WakeThenInspect,
    WakeThenFinish(Removal),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Machine {
    thread: Option<Thread>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Thread {
    id: Id,
    phase: Phase,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        if let Some(thread) = &mut self.thread {
            return thread.advance(line);
        }
        let number = line.strip_prefix("thread ").unwrap_or_default();
        self.thread = Some(Thread {
            id: Id(number.parse().unwrap_or_default()),
            phase: Phase::Idle,
        });
        "done".into()
    }
}

impl Thread {
    fn emit(&mut self, phase: Phase, output: impl Into<String>) -> String {
        self.phase = phase;
        output.into()
    }

    fn finish(&mut self, removal: Removal) -> String {
        self.emit(
            Phase::Idle,
            match removal {
                Removal::Cancel => "gave_up",
                Removal::Release => "done",
            },
        )
    }

    fn edit(&mut self, edit: Edit, old: State) -> String {
        let new = match edit {
            Edit::QueueWriter => old.append(self.id, Mode::Write),
            Edit::TransferReader => {
                if !old.has_writer() {
                    return self.emit(Phase::HeldCounted, "done");
                }
                State(old.0 - READER).append(self.id, Mode::Read)
            }
            Edit::Remove(_) => old.remove(self.id),
        };
        self.emit(
            Phase::Compare(edit, old, new),
            format!("cas 0 {} {}", old.0, new.0),
        )
    }

    fn inspect(&mut self, mode: Mode, state: State) -> String {
        if state.admitted(self.id, mode) {
            self.emit(Phase::HeldQueued(mode), "done")
        } else {
            self.emit(Phase::Waiting(mode), format!("wait 0 {}", state.0))
        }
    }

    fn after_edit(&mut self, edit: Edit, new: State) -> String {
        match edit {
            Edit::QueueWriter => self.inspect(Mode::Write, new),
            Edit::TransferReader if new.writer_at_front() => {
                self.emit(Phase::WakeThenInspect, WAKE)
            }
            Edit::TransferReader => self.inspect(Mode::Read, new),
            Edit::Remove(reason) if new.has_queue() => {
                self.emit(Phase::WakeThenFinish(reason), WAKE)
            }
            Edit::Remove(reason) => self.finish(reason),
        }
    }

    fn advance(&mut self, line: &str) -> String {
        use Phase::{
            Compare, CountReader, Downgrade, DropReader, HeldCounted, HeldQueued, Idle, Inspect,
            Load, Waiting, WakeThenFinish, WakeThenInspect,
        };
        let seen = || State(line.parse().unwrap_or_default());
        match self.phase {
            Idle if line == "lock_read" => self.emit(CountReader, format!("add 0 {READER}")),
            Idle => self.emit(Load(Edit::QueueWriter), "load 0"),
            CountReader => self.edit(Edit::TransferReader, State(seen().0 + READER)),
            HeldCounted => self.emit(DropReader, format!("add 0 {}", READER.wrapping_neg())),
            DropReader => {
                let remaining = State(seen().0 - READER);
                if remaining.writer_at_front() {
                    self.emit(WakeThenFinish(Removal::Release), WAKE)
                } else {
                    self.finish(Removal::Release)
                }
            }
            HeldQueued(Mode::Write) => {
                self.emit(Downgrade, format!("add 0 {}", WRITE.wrapping_neg()))
            }
            Downgrade => self.edit(Edit::Remove(Removal::Release), State(seen().0 - WRITE)),
            HeldQueued(Mode::Read) => self.emit(Load(Edit::Remove(Removal::Release)), "load 0"),
            Load(edit) => self.edit(edit, seen()),
            Compare(edit, old, new) => {
                let current = seen();
                if current == old {
                    self.after_edit(edit, new)
                } else {
                    self.edit(edit, current)
                }
            }
            Waiting(_) if line == "cancel" => {
                self.emit(Load(Edit::Remove(Removal::Cancel)), "load 0")
            }
            Waiting(mode) => self.emit(Inspect(mode), "load 0"),
            WakeThenInspect => self.emit(Inspect(Mode::Read), "load 0"),
            Inspect(mode) => self.inspect(mode, seen()),
            WakeThenFinish(reason) => self.finish(reason),
        }
    }
}
