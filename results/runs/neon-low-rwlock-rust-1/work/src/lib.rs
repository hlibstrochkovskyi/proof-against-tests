const READER_MASK: u32 = 0x0000_00FF;
const READER_INC: u32 = 1;
const WAITING_WRITER_SHIFT: u32 = 8;
const WAITING_WRITER_MASK: u32 = 0x0000_FF00;
const WAITING_WRITER_INC: u32 = 1 << WAITING_WRITER_SHIFT;
const WAITING_READER_SHIFT: u32 = 16;
const WAITING_READER_MASK: u32 = 0x00FF_0000;
const WAITING_READER_INC: u32 = 1 << WAITING_READER_SHIFT;
const WRITER_LOCKED: u32 = 1 << 31;
const WAKE_ALL_READERS: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct LockState(u32);

impl LockState {
    fn readers(self) -> u32 {
        self.0 & READER_MASK
    }

    fn waiting_writers(self) -> u32 {
        (self.0 & WAITING_WRITER_MASK) >> WAITING_WRITER_SHIFT
    }

    fn waiting_readers(self) -> u32 {
        (self.0 & WAITING_READER_MASK) >> WAITING_READER_SHIFT
    }

    fn is_writer_locked(self) -> bool {
        (self.0 & WRITER_LOCKED) != 0
    }

    fn can_read_acquire(self) -> bool {
        !self.is_writer_locked() && self.waiting_writers() == 0
    }

    fn can_write_acquire(self) -> bool {
        !self.is_writer_locked() && self.readers() == 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Word {
    State,
    WriterFutex,
    ReaderFutex,
}

impl Word {
    fn index(self) -> u8 {
        match self {
            Self::State => 0,
            Self::WriterFutex => 1,
            Self::ReaderFutex => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Op {
    Load(Word),
    Cas { word: Word, old: u32, new: u32 },
    Add { word: Word, delta: u32 },
    Wait { word: Word, expected: u32 },
    Wake { word: Word, count: u32 },
    Done,
}

impl Op {
    fn format(self) -> String {
        match self {
            Self::Load(word) => format!("load {}", word.index()),
            Self::Cas { word, old, new } => format!("cas {} {old} {new}", word.index()),
            Self::Add { word, delta } => format!("add {} {delta}", word.index()),
            Self::Wait { word, expected } => format!("wait {} {expected}", word.index()),
            Self::Wake { word, count } => format!("wake {} {count}", word.index()),
            Self::Done => "done".to_owned(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Request {
    LockRead,
    UnlockRead,
    LockWrite,
    UnlockWrite,
}

impl Request {
    fn parse(line: &str) -> Option<Self> {
        match line {
            "lock_read" => Some(Self::LockRead),
            "unlock_read" => Some(Self::UnlockRead),
            "lock_write" => Some(Self::LockWrite),
            "unlock_write" => Some(Self::UnlockWrite),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum WaitResult {
    Stale,
    Woke,
}

impl WaitResult {
    fn parse(line: &str) -> Option<Self> {
        match line {
            "stale" => Some(Self::Stale),
            "woke" => Some(Self::Woke),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Phase {
    #[default]
    Idle,
    ReadLoadState,
    ReadCasAcquire {
        expected: u32,
    },
    ReadLoadFutex {
        state: u32,
    },
    ReadCasRegister {
        expected: u32,
        futex: u32,
    },
    ReadWaiting,
    ReadUnregister,
    UnlockReadSub,
    UnlockReadBumpWriter,
    UnlockReadWakeWriter,
    WriteLoadState {
        is_waiting: bool,
    },
    WriteCasAcquire {
        expected: u32,
        is_waiting: bool,
    },
    WriteLoadFutex {
        state: u32,
    },
    WriteCasRegister {
        expected: u32,
        futex: u32,
    },
    WriteLoadFutexWaiting,
    WriteRecheckState {
        futex: u32,
    },
    WriteWaiting,
    UnlockWriteSub,
    UnlockWriteBumpWriter,
    UnlockWriteWakeWriter,
    UnlockWriteBumpReader,
    UnlockWriteWakeReader,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Machine {
    phase: Phase,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        self.step(line).format()
    }

    fn read_decide(&mut self, raw: u32) -> Op {
        let state = LockState(raw);
        if state.can_read_acquire() {
            self.phase = Phase::ReadCasAcquire { expected: raw };
            Op::Cas {
                word: Word::State,
                old: raw,
                new: raw.wrapping_add(READER_INC),
            }
        } else {
            self.phase = Phase::ReadLoadFutex { state: raw };
            Op::Load(Word::ReaderFutex)
        }
    }

    fn write_decide(&mut self, raw: u32, is_waiting: bool) -> Op {
        let state = LockState(raw);
        if state.can_write_acquire() {
            let new = if is_waiting {
                raw.wrapping_sub(WAITING_WRITER_INC) | WRITER_LOCKED
            } else {
                raw | WRITER_LOCKED
            };
            self.phase = Phase::WriteCasAcquire {
                expected: raw,
                is_waiting,
            };
            Op::Cas {
                word: Word::State,
                old: raw,
                new,
            }
        } else if is_waiting {
            self.phase = Phase::WriteLoadFutexWaiting;
            Op::Load(Word::WriterFutex)
        } else {
            self.phase = Phase::WriteLoadFutex { state: raw };
            Op::Load(Word::WriterFutex)
        }
    }

    fn step(&mut self, line: &str) -> Op {
        match self.phase {
            Phase::Idle => match Request::parse(line) {
                Some(Request::LockRead) => {
                    self.phase = Phase::ReadLoadState;
                    Op::Load(Word::State)
                }
                Some(Request::UnlockRead) => {
                    self.phase = Phase::UnlockReadSub;
                    Op::Add {
                        word: Word::State,
                        delta: READER_INC.wrapping_neg(),
                    }
                }
                Some(Request::LockWrite) => {
                    self.phase = Phase::WriteLoadState { is_waiting: false };
                    Op::Load(Word::State)
                }
                Some(Request::UnlockWrite) => {
                    self.phase = Phase::UnlockWriteSub;
                    Op::Add {
                        word: Word::State,
                        delta: WRITER_LOCKED.wrapping_neg(),
                    }
                }
                None => Op::Done,
            },
            Phase::ReadLoadState => {
                let raw = line.parse::<u32>().unwrap_or(0);
                self.read_decide(raw)
            }
            Phase::ReadCasAcquire { expected } => {
                let seen = line.parse::<u32>().unwrap_or(0);
                if seen == expected {
                    self.phase = Phase::Idle;
                    Op::Done
                } else {
                    self.read_decide(seen)
                }
            }
            Phase::ReadLoadFutex { state } => {
                let futex = line.parse::<u32>().unwrap_or(0);
                self.phase = Phase::ReadCasRegister {
                    expected: state,
                    futex,
                };
                Op::Cas {
                    word: Word::State,
                    old: state,
                    new: state.wrapping_add(WAITING_READER_INC),
                }
            }
            Phase::ReadCasRegister { expected, futex } => {
                let seen = line.parse::<u32>().unwrap_or(0);
                if seen == expected {
                    self.phase = Phase::ReadWaiting;
                    Op::Wait {
                        word: Word::ReaderFutex,
                        expected: futex,
                    }
                } else {
                    self.read_decide(seen)
                }
            }
            Phase::ReadWaiting => {
                let _result = WaitResult::parse(line);
                self.phase = Phase::ReadUnregister;
                Op::Add {
                    word: Word::State,
                    delta: WAITING_READER_INC.wrapping_neg(),
                }
            }
            Phase::ReadUnregister => {
                let old = line.parse::<u32>().unwrap_or(0);
                let current = old.wrapping_sub(WAITING_READER_INC);
                self.read_decide(current)
            }
            Phase::UnlockReadSub => {
                let old = line.parse::<u32>().unwrap_or(0);
                let state = LockState(old);
                if state.readers() == 1 && state.waiting_writers() > 0 {
                    self.phase = Phase::UnlockReadBumpWriter;
                    Op::Add {
                        word: Word::WriterFutex,
                        delta: 1,
                    }
                } else {
                    self.phase = Phase::Idle;
                    Op::Done
                }
            }
            Phase::UnlockReadBumpWriter => {
                self.phase = Phase::UnlockReadWakeWriter;
                Op::Wake {
                    word: Word::WriterFutex,
                    count: 1,
                }
            }
            Phase::UnlockReadWakeWriter
            | Phase::UnlockWriteWakeWriter
            | Phase::UnlockWriteWakeReader => {
                self.phase = Phase::Idle;
                Op::Done
            }
            Phase::WriteLoadState { is_waiting } => {
                let raw = line.parse::<u32>().unwrap_or(0);
                self.write_decide(raw, is_waiting)
            }
            Phase::WriteCasAcquire {
                expected,
                is_waiting,
            } => {
                let seen = line.parse::<u32>().unwrap_or(0);
                if seen == expected {
                    self.phase = Phase::Idle;
                    Op::Done
                } else {
                    self.write_decide(seen, is_waiting)
                }
            }
            Phase::WriteLoadFutex { state } => {
                let futex = line.parse::<u32>().unwrap_or(0);
                self.phase = Phase::WriteCasRegister {
                    expected: state,
                    futex,
                };
                Op::Cas {
                    word: Word::State,
                    old: state,
                    new: state.wrapping_add(WAITING_WRITER_INC),
                }
            }
            Phase::WriteCasRegister { expected, futex } => {
                let seen = line.parse::<u32>().unwrap_or(0);
                if seen == expected {
                    self.phase = Phase::WriteWaiting;
                    Op::Wait {
                        word: Word::WriterFutex,
                        expected: futex,
                    }
                } else {
                    self.write_decide(seen, false)
                }
            }
            Phase::WriteLoadFutexWaiting => {
                let futex = line.parse::<u32>().unwrap_or(0);
                self.phase = Phase::WriteRecheckState { futex };
                Op::Load(Word::State)
            }
            Phase::WriteRecheckState { futex } => {
                let raw = line.parse::<u32>().unwrap_or(0);
                if LockState(raw).can_write_acquire() {
                    self.write_decide(raw, true)
                } else {
                    self.phase = Phase::WriteWaiting;
                    Op::Wait {
                        word: Word::WriterFutex,
                        expected: futex,
                    }
                }
            }
            Phase::WriteWaiting => {
                let _result = WaitResult::parse(line);
                self.phase = Phase::WriteLoadState { is_waiting: true };
                Op::Load(Word::State)
            }
            Phase::UnlockWriteSub => {
                let old = line.parse::<u32>().unwrap_or(0);
                let state = LockState(old);
                if state.waiting_writers() > 0 {
                    self.phase = Phase::UnlockWriteBumpWriter;
                    Op::Add {
                        word: Word::WriterFutex,
                        delta: 1,
                    }
                } else if state.waiting_readers() > 0 {
                    self.phase = Phase::UnlockWriteBumpReader;
                    Op::Add {
                        word: Word::ReaderFutex,
                        delta: 1,
                    }
                } else {
                    self.phase = Phase::Idle;
                    Op::Done
                }
            }
            Phase::UnlockWriteBumpWriter => {
                self.phase = Phase::UnlockWriteWakeWriter;
                Op::Wake {
                    word: Word::WriterFutex,
                    count: 1,
                }
            }
            Phase::UnlockWriteBumpReader => {
                self.phase = Phase::UnlockWriteWakeReader;
                Op::Wake {
                    word: Word::ReaderFutex,
                    count: WAKE_ALL_READERS,
                }
            }
        }
    }
}
