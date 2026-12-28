const WORD_STATE: u32 = 0;
const WORD_WRITER_WAITERS: u32 = 1;
const WORD_READER_SEQ: u32 = 2;
const WORD_WRITER_SEQ: u32 = 3;
const WORD_READER_WAITERS: u32 = 4;

const WRITER_LOCKED: u32 = 1 << 30;
const WRITER_WAITING: u32 = 1 << 31;
const READER_MASK: u32 = (1 << 30) - 1;
const MAX_THREADS: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Phase {
    Idle,
    ReadLoadState,
    ReadCas(u32),
    ReadWaitAdd,
    ReadWaitLoadSeq,
    ReadWaitLoadState(u32),
    ReadWaitCas(u32, u32),
    ReadWait(u32),
    ReadWaitSub,
    ReadWaitSubRetry,
    UnlockReadSub,
    UnlockReadWakeAdd,
    UnlockReadWake,
    WriteFastLoad,
    WriteFastCas,
    WriteSlowAddWaiter,
    WriteSlowLoadSeq,
    WriteSlowLoadState(u32),
    WriteSlowCasAcquire(u32),
    WriteSlowSubWaiter,
    WriteSlowClearFlag,
    WriteSlowCasFlag(u32),
    WriteSlowWait(u32),
    UnlockWriteLoadState,
    UnlockWriteLoadWaiters(u32),
    UnlockWriteCas(u32, bool, bool),
    UnlockWriteLoadReaderWaiters,
    UnlockWriteWakeWriterAdd(bool),
    UnlockWriteWakeWriter(bool),
    UnlockWriteWakeReaderAdd,
    UnlockWriteWakeReader,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Machine {
    state: Phase,
}

impl Default for Machine {
    fn default() -> Self {
        Self::new()
    }
}

impl Machine {
    pub fn new() -> Self {
        Self { state: Phase::Idle }
    }

    pub fn answer(&mut self, line: &str) -> String {
        match self.state {
            Phase::Idle => self.on_request(line),
            Phase::ReadLoadState => self.on_read_load_state(parse_u32(line)),
            Phase::ReadCas(expected) => self.on_read_cas(expected, parse_u32(line)),
            Phase::ReadWaitAdd => {
                self.state = Phase::ReadWaitLoadSeq;
                format!("load {WORD_READER_SEQ}")
            }
            Phase::ReadWaitLoadSeq => {
                self.state = Phase::ReadWaitLoadState(parse_u32(line));
                format!("load {WORD_STATE}")
            }
            Phase::ReadWaitLoadState(rseq) => self.on_read_wait_load_state(rseq, parse_u32(line)),
            Phase::ReadWaitCas(rseq, expected) => {
                if parse_u32(line) == expected {
                    self.state = Phase::ReadWaitSub;
                    format!("add {WORD_READER_WAITERS} {}", u32::MAX)
                } else {
                    self.state = Phase::ReadWaitLoadState(rseq);
                    format!("load {WORD_STATE}")
                }
            }
            Phase::ReadWait(rseq) => {
                let _ = rseq;
                self.state = Phase::ReadWaitSubRetry;
                format!("add {WORD_READER_WAITERS} {}", u32::MAX)
            }
            Phase::ReadWaitSub
            | Phase::UnlockReadWake
            | Phase::UnlockWriteWakeReader
            | Phase::WriteSlowClearFlag => {
                self.state = Phase::Idle;
                "done".to_owned()
            }
            Phase::ReadWaitSubRetry => {
                self.state = Phase::ReadLoadState;
                format!("load {WORD_STATE}")
            }
            Phase::UnlockReadSub => {
                let seen = parse_u32(line);
                let new_s = seen.wrapping_sub(1);
                if (new_s & READER_MASK) == 0 && (new_s & WRITER_WAITING) != 0 {
                    self.state = Phase::UnlockReadWakeAdd;
                    format!("add {WORD_WRITER_SEQ} 1")
                } else {
                    self.state = Phase::Idle;
                    "done".to_owned()
                }
            }
            Phase::UnlockReadWakeAdd => {
                self.state = Phase::UnlockReadWake;
                format!("wake {WORD_WRITER_SEQ} 1")
            }
            Phase::WriteFastLoad => self.on_write_fast_load(parse_u32(line)),
            Phase::WriteFastCas => {
                if parse_u32(line) == 0 {
                    self.state = Phase::Idle;
                    "done".to_owned()
                } else {
                    self.state = Phase::WriteSlowAddWaiter;
                    format!("add {WORD_WRITER_WAITERS} 1")
                }
            }
            Phase::WriteSlowAddWaiter => {
                self.state = Phase::WriteSlowLoadSeq;
                format!("load {WORD_WRITER_SEQ}")
            }
            Phase::WriteSlowLoadSeq => {
                self.state = Phase::WriteSlowLoadState(parse_u32(line));
                format!("load {WORD_STATE}")
            }
            Phase::WriteSlowLoadState(wseq) => self.on_write_slow_load_state(wseq, parse_u32(line)),
            Phase::WriteSlowCasAcquire(expected) => {
                if parse_u32(line) == expected {
                    self.state = Phase::WriteSlowSubWaiter;
                    format!("add {WORD_WRITER_WAITERS} {}", u32::MAX)
                } else {
                    self.state = Phase::WriteSlowLoadSeq;
                    format!("load {WORD_WRITER_SEQ}")
                }
            }
            Phase::WriteSlowSubWaiter => {
                if parse_u32(line) == 1 {
                    self.state = Phase::WriteSlowClearFlag;
                    format!(
                        "cas {WORD_STATE} {} {WRITER_LOCKED}",
                        WRITER_LOCKED | WRITER_WAITING
                    )
                } else {
                    self.state = Phase::Idle;
                    "done".to_owned()
                }
            }
            Phase::WriteSlowCasFlag(wseq) => {
                self.state = Phase::WriteSlowLoadState(wseq);
                format!("load {WORD_STATE}")
            }
            Phase::WriteSlowWait(wseq) => {
                let _ = wseq;
                self.state = Phase::WriteSlowLoadSeq;
                format!("load {WORD_WRITER_SEQ}")
            }
            Phase::UnlockWriteLoadState => {
                let s = parse_u32(line);
                self.state = Phase::UnlockWriteLoadWaiters(s);
                format!("load {WORD_WRITER_WAITERS}")
            }
            Phase::UnlockWriteLoadWaiters(s) => {
                let ww = parse_u32(line);
                if ww > 0 {
                    let new_s = (s & !WRITER_LOCKED) | WRITER_WAITING;
                    self.state = Phase::UnlockWriteCas(s, true, false);
                    format!("cas {WORD_STATE} {s} {new_s}")
                } else {
                    let new_s = s & !(WRITER_LOCKED | WRITER_WAITING);
                    let wake_writer = (s & WRITER_WAITING) != 0;
                    self.state = Phase::UnlockWriteCas(s, wake_writer, true);
                    format!("cas {WORD_STATE} {s} {new_s}")
                }
            }
            Phase::UnlockWriteCas(expected, wake_writer, check_readers) => {
                if parse_u32(line) == expected {
                    if wake_writer {
                        self.state = Phase::UnlockWriteWakeWriterAdd(check_readers);
                        format!("add {WORD_WRITER_SEQ} 1")
                    } else if check_readers {
                        self.state = Phase::UnlockWriteLoadReaderWaiters;
                        format!("load {WORD_READER_WAITERS}")
                    } else {
                        self.state = Phase::Idle;
                        "done".to_owned()
                    }
                } else {
                    self.state = Phase::UnlockWriteLoadState;
                    format!("load {WORD_STATE}")
                }
            }
            Phase::UnlockWriteLoadReaderWaiters => {
                if parse_u32(line) > 0 {
                    self.state = Phase::UnlockWriteWakeReaderAdd;
                    format!("add {WORD_READER_SEQ} 1")
                } else {
                    self.state = Phase::Idle;
                    "done".to_owned()
                }
            }
            Phase::UnlockWriteWakeWriterAdd(check_readers) => {
                self.state = Phase::UnlockWriteWakeWriter(check_readers);
                format!("wake {WORD_WRITER_SEQ} 1")
            }
            Phase::UnlockWriteWakeWriter(check_readers) => {
                if check_readers {
                    self.state = Phase::UnlockWriteLoadReaderWaiters;
                    format!("load {WORD_READER_WAITERS}")
                } else {
                    self.state = Phase::Idle;
                    "done".to_owned()
                }
            }
            Phase::UnlockWriteWakeReaderAdd => {
                self.state = Phase::UnlockWriteWakeReader;
                format!("wake {WORD_READER_SEQ} {MAX_THREADS}")
            }
        }
    }

    fn on_request(&mut self, line: &str) -> String {
        match line {
            "lock_read" => {
                self.state = Phase::ReadLoadState;
                format!("load {WORD_STATE}")
            }
            "unlock_read" => {
                self.state = Phase::UnlockReadSub;
                format!("add {WORD_STATE} {}", u32::MAX)
            }
            "lock_write" => {
                self.state = Phase::WriteFastLoad;
                format!("load {WORD_STATE}")
            }
            "unlock_write" => {
                self.state = Phase::UnlockWriteLoadState;
                format!("load {WORD_STATE}")
            }
            _ => "done".to_owned(),
        }
    }

    fn on_read_load_state(&mut self, s: u32) -> String {
        if (s & (WRITER_LOCKED | WRITER_WAITING)) == 0 {
            self.state = Phase::ReadCas(s);
            format!("cas {WORD_STATE} {s} {}", s.wrapping_add(1))
        } else {
            self.state = Phase::ReadWaitAdd;
            format!("add {WORD_READER_WAITERS} 1")
        }
    }

    fn on_read_cas(&mut self, expected: u32, seen: u32) -> String {
        if seen == expected {
            self.state = Phase::Idle;
            "done".to_owned()
        } else {
            self.on_read_load_state(seen)
        }
    }

    fn on_read_wait_load_state(&mut self, rseq: u32, s: u32) -> String {
        if (s & (WRITER_LOCKED | WRITER_WAITING)) == 0 {
            self.state = Phase::ReadWaitCas(rseq, s);
            format!("cas {WORD_STATE} {s} {}", s.wrapping_add(1))
        } else {
            self.state = Phase::ReadWait(rseq);
            format!("wait {WORD_READER_SEQ} {rseq}")
        }
    }

    fn on_write_fast_load(&mut self, s: u32) -> String {
        if s == 0 {
            self.state = Phase::WriteFastCas;
            format!("cas {WORD_STATE} 0 {WRITER_LOCKED}")
        } else {
            self.state = Phase::WriteSlowAddWaiter;
            format!("add {WORD_WRITER_WAITERS} 1")
        }
    }

    fn on_write_slow_load_state(&mut self, wseq: u32, s: u32) -> String {
        if (s & (WRITER_LOCKED | READER_MASK)) == 0 {
            let new_s = s | WRITER_LOCKED;
            self.state = Phase::WriteSlowCasAcquire(s);
            format!("cas {WORD_STATE} {s} {new_s}")
        } else if (s & WRITER_WAITING) == 0 {
            let new_s = s | WRITER_WAITING;
            self.state = Phase::WriteSlowCasFlag(wseq);
            format!("cas {WORD_STATE} {s} {new_s}")
        } else {
            self.state = Phase::WriteSlowWait(wseq);
            format!("wait {WORD_WRITER_SEQ} {wseq}")
        }
    }
}

fn parse_u32(line: &str) -> u32 {
    line.trim().parse::<u32>().unwrap_or(0)
}
