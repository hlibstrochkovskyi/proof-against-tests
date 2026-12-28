const READER: u32 = 1;
const READER_MASK: u32 = 0xFF;
const WRITER: u32 = 0x100;
const WAITER: u32 = 0x200;
const WAITER_MASK: u32 = 0xFFFF_FE00;
const THREADS: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Word {
    State,
    Sleepers,
}

impl Word {
    fn index(self) -> u32 {
        match self {
            Self::State => 0,
            Self::Sleepers => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Lock(u32);

impl Lock {
    fn readers(self) -> u32 {
        self.0 & READER_MASK
    }

    fn read_blocked(self) -> bool {
        self.0 & (WRITER | WAITER_MASK) != 0
    }

    fn write_free(self) -> bool {
        self.0 & (READER_MASK | WRITER) == 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Op {
    Load(Word),
    Cas(Word, u32, u32),
    Add(Word, u32),
    Wait(Word, u32),
    Wake(Word, u32),
    Done,
}

impl Op {
    fn render(self) -> String {
        match self {
            Self::Load(word) => format!("load {}", word.index()),
            Self::Cas(word, old, new) => format!("cas {} {old} {new}", word.index()),
            Self::Add(word, delta) => format!("add {} {delta}", word.index()),
            Self::Wait(word, value) => format!("wait {} {value}", word.index()),
            Self::Wake(word, count) => format!("wake {} {count}", word.index()),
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Stage {
    #[default]
    Idle,
    ReadLoad,
    ReadCas(Lock),
    ReadSleepers(Lock),
    ReadWait,
    ReadUnsleep,
    ReadRelease,
    WriteCas,
    WriteRegister,
    WriteLoad,
    WriteAcquire(Lock),
    WriteSleepers(Lock),
    WriteWait,
    WriteUnsleep,
    WriteRelease,
    ReleaseCheck,
    ReleaseWake,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Machine {
    stage: Stage,
    sleeping: bool,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        let op = if self.stage == Stage::Idle {
            match Request::parse(line) {
                Some(request) => self.start(request),
                None => self.finish(),
            }
        } else {
            self.advance(line.parse().unwrap_or_default())
        };
        op.render()
    }

    fn start(&mut self, request: Request) -> Op {
        self.sleeping = false;
        match request {
            Request::LockRead => {
                self.stage = Stage::ReadLoad;
                Op::Load(Word::State)
            }
            Request::LockWrite => {
                self.stage = Stage::WriteCas;
                Op::Cas(Word::State, 0, WRITER)
            }
            Request::UnlockRead => {
                self.stage = Stage::ReadRelease;
                Op::Add(Word::State, READER.wrapping_neg())
            }
            Request::UnlockWrite => {
                self.stage = Stage::WriteRelease;
                Op::Add(Word::State, WRITER.wrapping_neg())
            }
        }
    }

    fn advance(&mut self, value: u32) -> Op {
        match self.stage {
            Stage::Idle | Stage::ReadUnsleep | Stage::WriteUnsleep | Stage::ReleaseWake => {
                self.finish()
            }
            Stage::ReadLoad => self.read_decide(Lock(value)),
            Stage::ReadCas(expected) => {
                if value == expected.0 {
                    self.acquired(Stage::ReadUnsleep)
                } else {
                    self.read_decide(Lock(value))
                }
            }
            Stage::ReadSleepers(lock) => {
                self.stage = Stage::ReadWait;
                Op::Wait(Word::State, lock.0)
            }
            Stage::ReadWait => {
                self.stage = Stage::ReadLoad;
                Op::Load(Word::State)
            }
            Stage::ReadRelease => {
                if Lock(value).readers() == 1 {
                    self.stage = Stage::ReleaseCheck;
                    Op::Load(Word::Sleepers)
                } else {
                    self.finish()
                }
            }
            Stage::WriteCas => {
                if value == 0 {
                    self.finish()
                } else {
                    self.stage = Stage::WriteRegister;
                    Op::Add(Word::State, WAITER)
                }
            }
            Stage::WriteRegister => self.write_decide(Lock(value.wrapping_add(WAITER))),
            Stage::WriteLoad => self.write_decide(Lock(value)),
            Stage::WriteAcquire(expected) => {
                if value == expected.0 {
                    self.acquired(Stage::WriteUnsleep)
                } else {
                    self.write_decide(Lock(value))
                }
            }
            Stage::WriteSleepers(lock) => {
                self.stage = Stage::WriteWait;
                Op::Wait(Word::State, lock.0)
            }
            Stage::WriteWait => {
                self.stage = Stage::WriteLoad;
                Op::Load(Word::State)
            }
            Stage::WriteRelease => {
                self.stage = Stage::ReleaseCheck;
                Op::Load(Word::Sleepers)
            }
            Stage::ReleaseCheck => {
                if value > 0 {
                    self.stage = Stage::ReleaseWake;
                    Op::Wake(Word::State, THREADS)
                } else {
                    self.finish()
                }
            }
        }
    }

    fn read_decide(&mut self, lock: Lock) -> Op {
        if lock.read_blocked() {
            if self.sleeping {
                self.stage = Stage::ReadWait;
                Op::Wait(Word::State, lock.0)
            } else {
                self.sleeping = true;
                self.stage = Stage::ReadSleepers(lock);
                Op::Add(Word::Sleepers, 1)
            }
        } else {
            self.stage = Stage::ReadCas(lock);
            Op::Cas(Word::State, lock.0, lock.0.wrapping_add(READER))
        }
    }

    fn write_decide(&mut self, lock: Lock) -> Op {
        if lock.write_free() {
            self.stage = Stage::WriteAcquire(lock);
            let leaving_queue = lock.0.wrapping_sub(WAITER);
            Op::Cas(Word::State, lock.0, leaving_queue.wrapping_add(WRITER))
        } else if self.sleeping {
            self.stage = Stage::WriteWait;
            Op::Wait(Word::State, lock.0)
        } else {
            self.sleeping = true;
            self.stage = Stage::WriteSleepers(lock);
            Op::Add(Word::Sleepers, 1)
        }
    }

    fn acquired(&mut self, unsleep: Stage) -> Op {
        if self.sleeping {
            self.stage = unsleep;
            Op::Add(Word::Sleepers, u32::MAX)
        } else {
            self.finish()
        }
    }

    fn finish(&mut self) -> Op {
        self.stage = Stage::Idle;
        self.sleeping = false;
        Op::Done
    }
}
