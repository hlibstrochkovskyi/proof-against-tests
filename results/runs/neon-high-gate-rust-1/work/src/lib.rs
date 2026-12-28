const STATE_WORD: u8 = 0;
const MAX_THREADS: u32 = 6;
const WRITE_BIT: u32 = 1 << 6;
const QUEUE_SHIFT: u32 = 7;
const HOLDER_MASK: u32 = 0x3F;
const NIBBLE_MASK: u32 = 0xF;
const THREAD_CODE_MASK: u32 = 0x7;
const WAITER_WRITE_BIT: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ThreadId {
    T1,
    T2,
    T3,
    T4,
    T5,
    T6,
}

impl ThreadId {
    fn bit(self) -> u8 {
        match self {
            Self::T1 => 1,
            Self::T2 => 2,
            Self::T3 => 4,
            Self::T4 => 8,
            Self::T5 => 16,
            Self::T6 => 32,
        }
    }

    fn code(self) -> u32 {
        match self {
            Self::T1 => 1,
            Self::T2 => 2,
            Self::T3 => 3,
            Self::T4 => 4,
            Self::T5 => 5,
            Self::T6 => 6,
        }
    }

    fn from_code(code: u32) -> Option<Self> {
        match code {
            1 => Some(Self::T1),
            2 => Some(Self::T2),
            3 => Some(Self::T3),
            4 => Some(Self::T4),
            5 => Some(Self::T5),
            6 => Some(Self::T6),
            _ => None,
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "1" => Some(Self::T1),
            "2" => Some(Self::T2),
            "3" => Some(Self::T3),
            "4" => Some(Self::T4),
            "5" => Some(Self::T5),
            "6" => Some(Self::T6),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct ThreadSet(u8);

impl ThreadSet {
    const EMPTY: Self = Self(0);

    fn singleton(id: ThreadId) -> Self {
        Self(id.bit())
    }

    fn from_raw(raw: u32) -> Self {
        Self(u8::try_from(raw & HOLDER_MASK).unwrap_or(0))
    }

    fn bits(self) -> u8 {
        self.0
    }

    fn is_empty(self) -> bool {
        self.0 == 0
    }

    fn contains(self, id: ThreadId) -> bool {
        (self.0 & id.bit()) != 0
    }

    fn insert(self, id: ThreadId) -> Self {
        Self(self.0 | id.bit())
    }

    fn remove(self, id: ThreadId) -> Self {
        Self(self.0 & !id.bit())
    }

    fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    fn single_thread(self) -> Option<ThreadId> {
        match self.0 {
            1 => Some(ThreadId::T1),
            2 => Some(ThreadId::T2),
            4 => Some(ThreadId::T3),
            8 => Some(ThreadId::T4),
            16 => Some(ThreadId::T5),
            32 => Some(ThreadId::T6),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum LockMode {
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Waiter {
    thread: ThreadId,
    mode: LockMode,
}

impl Waiter {
    fn encode(self) -> u32 {
        let mode_bit = match self.mode {
            LockMode::Read => 0,
            LockMode::Write => WAITER_WRITE_BIT,
        };
        self.thread.code() | mode_bit
    }

    fn decode(nibble: u32) -> Option<Self> {
        let thread = ThreadId::from_code(nibble & THREAD_CODE_MASK)?;
        let mode = if (nibble & WAITER_WRITE_BIT) == 0 {
            LockMode::Read
        } else {
            LockMode::Write
        };
        Some(Self { thread, mode })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct WaitQueue([Option<Waiter>; 5]);

impl WaitQueue {
    const EMPTY: Self = Self([None; 5]);

    fn from_slots(iter: impl IntoIterator<Item = Waiter>) -> Self {
        let mut iter = iter.into_iter();
        Self([
            iter.next(),
            iter.next(),
            iter.next(),
            iter.next(),
            iter.next(),
        ])
    }

    fn is_empty(self) -> bool {
        let [head, _, _, _, _] = self.0;
        head.is_none()
    }

    fn encode(self) -> u32 {
        let [s0, s1, s2, s3, s4] = self.0;
        let slot = |item: Option<Waiter>| item.map_or(0, Waiter::encode);
        slot(s0) | (slot(s1) << 4) | (slot(s2) << 8) | (slot(s3) << 12) | (slot(s4) << 16)
    }

    fn decode(bits: u32) -> Self {
        Self([
            Waiter::decode(bits & NIBBLE_MASK),
            Waiter::decode((bits >> 4) & NIBBLE_MASK),
            Waiter::decode((bits >> 8) & NIBBLE_MASK),
            Waiter::decode((bits >> 12) & NIBBLE_MASK),
            Waiter::decode((bits >> 16) & NIBBLE_MASK),
        ])
    }

    fn push(self, waiter: Waiter) -> Self {
        Self::from_slots(self.0.into_iter().flatten().chain(core::iter::once(waiter)))
    }

    fn remove(self, id: ThreadId) -> Self {
        Self::from_slots(self.0.into_iter().flatten().filter(|w| w.thread != id))
    }

    fn pop_front(self) -> (Option<Waiter>, Self) {
        let [head, s1, s2, s3, s4] = self.0;
        (head, Self([s1, s2, s3, s4, None]))
    }

    fn pop_leading_readers(self) -> (ThreadSet, Self) {
        let mut readers = ThreadSet::EMPTY;
        let mut queue = self;
        while let (
            Some(Waiter {
                thread,
                mode: LockMode::Read,
            }),
            rest,
        ) = queue.pop_front()
        {
            readers = readers.insert(thread);
            queue = rest;
        }
        (readers, queue)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum AcquireOutcome {
    Granted,
    Enqueued,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum LockState {
    Free,
    WriteHeld {
        holder: ThreadId,
        queue: WaitQueue,
    },
    ReadHeld {
        readers: ThreadSet,
        queue: WaitQueue,
    },
}

impl LockState {
    fn solo(id: ThreadId, mode: LockMode) -> Self {
        match mode {
            LockMode::Read => Self::ReadHeld {
                readers: ThreadSet::singleton(id),
                queue: WaitQueue::EMPTY,
            },
            LockMode::Write => Self::WriteHeld {
                holder: id,
                queue: WaitQueue::EMPTY,
            },
        }
    }

    fn encode(self) -> u32 {
        match self {
            Self::Free => 0,
            Self::WriteHeld { holder, queue } => {
                u32::from(holder.bit()) | WRITE_BIT | (queue.encode() << QUEUE_SHIFT)
            }
            Self::ReadHeld { readers, queue } => {
                u32::from(readers.bits()) | (queue.encode() << QUEUE_SHIFT)
            }
        }
    }

    fn decode(raw: u32) -> Self {
        let holders = ThreadSet::from_raw(raw);
        if holders.is_empty() {
            return Self::Free;
        }
        let queue = WaitQueue::decode(raw >> QUEUE_SHIFT);
        if (raw & WRITE_BIT) != 0
            && let Some(holder) = holders.single_thread()
        {
            return Self::WriteHeld { holder, queue };
        }
        Self::ReadHeld {
            readers: holders,
            queue,
        }
    }

    fn is_holder(self, id: ThreadId) -> bool {
        match self {
            Self::Free => false,
            Self::WriteHeld { holder, .. } => holder == id,
            Self::ReadHeld { readers, .. } => readers.contains(id),
        }
    }

    fn promote_from_free(queue: WaitQueue) -> (Self, bool) {
        match queue.pop_front() {
            (None, _) => (Self::Free, false),
            (
                Some(Waiter {
                    thread,
                    mode: LockMode::Write,
                }),
                rest,
            ) => (
                Self::WriteHeld {
                    holder: thread,
                    queue: rest,
                },
                true,
            ),
            (
                Some(Waiter {
                    thread,
                    mode: LockMode::Read,
                }),
                rest,
            ) => {
                let (more_readers, remaining) = rest.pop_leading_readers();
                (
                    Self::ReadHeld {
                        readers: more_readers.insert(thread),
                        queue: remaining,
                    },
                    true,
                )
            }
        }
    }

    fn try_acquire(self, id: ThreadId, mode: LockMode) -> (Self, AcquireOutcome) {
        match self {
            Self::Free => (Self::solo(id, mode), AcquireOutcome::Granted),
            Self::ReadHeld { readers, queue } => match mode {
                LockMode::Read if queue.is_empty() => (
                    Self::ReadHeld {
                        readers: readers.insert(id),
                        queue,
                    },
                    AcquireOutcome::Granted,
                ),
                LockMode::Read | LockMode::Write => (
                    Self::ReadHeld {
                        readers,
                        queue: queue.push(Waiter { thread: id, mode }),
                    },
                    AcquireOutcome::Enqueued,
                ),
            },
            Self::WriteHeld { holder, queue } => (
                Self::WriteHeld {
                    holder,
                    queue: queue.push(Waiter { thread: id, mode }),
                },
                AcquireOutcome::Enqueued,
            ),
        }
    }

    fn release_holder(self, id: ThreadId) -> (Self, bool) {
        match self {
            Self::Free => (Self::Free, false),
            Self::WriteHeld { holder, queue } => {
                if holder == id {
                    Self::promote_from_free(queue)
                } else {
                    (Self::WriteHeld { holder, queue }, false)
                }
            }
            Self::ReadHeld { readers, queue } => {
                let remaining = readers.remove(id);
                if remaining.is_empty() {
                    Self::promote_from_free(queue)
                } else {
                    (
                        Self::ReadHeld {
                            readers: remaining,
                            queue,
                        },
                        false,
                    )
                }
            }
        }
    }

    fn cancel_thread(self, id: ThreadId) -> (Self, bool) {
        if self.is_holder(id) {
            return self.release_holder(id);
        }
        match self {
            Self::Free => (Self::Free, false),
            Self::WriteHeld { holder, queue } => (
                Self::WriteHeld {
                    holder,
                    queue: queue.remove(id),
                },
                false,
            ),
            Self::ReadHeld { readers, queue } => {
                let without_id = queue.remove(id);
                let (promoted, rest) = without_id.pop_leading_readers();
                let woke_any = !promoted.is_empty();
                (
                    Self::ReadHeld {
                        readers: readers.union(promoted),
                        queue: rest,
                    },
                    woke_any,
                )
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WaitOutcome {
    Stale,
    Woke,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Input {
    Thread(ThreadId),
    LockRead,
    LockWrite,
    Unlock,
    Number(u32),
    Wait(WaitOutcome),
    Invalid,
}

impl Input {
    fn parse(line: &str) -> Self {
        match line {
            "lock_read" => Self::LockRead,
            "lock_write" => Self::LockWrite,
            "unlock" => Self::Unlock,
            "stale" => Self::Wait(WaitOutcome::Stale),
            "woke" => Self::Wait(WaitOutcome::Woke),
            "cancel" => Self::Wait(WaitOutcome::Cancel),
            other => {
                if let Some(rest) = other.strip_prefix("thread ")
                    && let Some(id) = ThreadId::parse(rest)
                {
                    return Self::Thread(id);
                }
                other.parse::<u32>().map_or(Self::Invalid, Self::Number)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Output {
    Load(u8),
    Cas { word: u8, old: u32, new: u32 },
    Wait { word: u8, expected: u32 },
    Wake { word: u8, count: u32 },
    Done,
    GaveUp,
}

impl Output {
    fn format(self) -> String {
        match self {
            Self::Load(word) => format!("load {word}"),
            Self::Cas { word, old, new } => format!("cas {word} {old} {new}"),
            Self::Wait { word, expected } => format!("wait {word} {expected}"),
            Self::Wake { word, count } => format!("wake {word} {count}"),
            Self::Done => "done".to_owned(),
            Self::GaveUp => "gave_up".to_owned(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Phase {
    Idle,
    Holding(LockMode),
    Acquiring { mode: LockMode, expected: u32 },
    Waiting { mode: LockMode },
    WaitingLoad { mode: LockMode },
    CancellingLoad,
    CancellingCas { expected: u32, woke_any: bool },
    CancellingWake,
    UnlockingCas { expected: u32, woke_any: bool },
    UnlockingWake,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum ThreadState {
    #[default]
    Unassigned,
    Assigned {
        id: ThreadId,
        phase: Phase,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Machine {
    state: ThreadState,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        self.step(Input::parse(line)).format()
    }

    fn step(&mut self, input: Input) -> Output {
        match self.state {
            ThreadState::Unassigned => match input {
                Input::Thread(id) => {
                    self.state = ThreadState::Assigned {
                        id,
                        phase: Phase::Idle,
                    };
                    Output::Done
                }
                Input::LockRead
                | Input::LockWrite
                | Input::Unlock
                | Input::Number(_)
                | Input::Wait(_)
                | Input::Invalid => Output::Done,
            },
            ThreadState::Assigned { id, phase } => {
                let (next_phase, output) = step_assigned(id, phase, input);
                self.state = ThreadState::Assigned {
                    id,
                    phase: next_phase,
                };
                output
            }
        }
    }
}

fn step_assigned(id: ThreadId, phase: Phase, input: Input) -> (Phase, Output) {
    match (phase, input) {
        (Phase::Idle, Input::LockRead) => start_acquire(id, LockMode::Read),
        (Phase::Idle, Input::LockWrite) => start_acquire(id, LockMode::Write),
        (Phase::Acquiring { mode, expected }, Input::Number(seen)) => {
            if seen == expected {
                let (next, outcome) = LockState::decode(expected).try_acquire(id, mode);
                match outcome {
                    AcquireOutcome::Granted => (Phase::Holding(mode), Output::Done),
                    AcquireOutcome::Enqueued => (
                        Phase::Waiting { mode },
                        Output::Wait {
                            word: STATE_WORD,
                            expected: next.encode(),
                        },
                    ),
                }
            } else {
                let (next, _) = LockState::decode(seen).try_acquire(id, mode);
                (
                    Phase::Acquiring {
                        mode,
                        expected: seen,
                    },
                    Output::Cas {
                        word: STATE_WORD,
                        old: seen,
                        new: next.encode(),
                    },
                )
            }
        }
        (Phase::Waiting { mode }, Input::Wait(outcome)) => match outcome {
            WaitOutcome::Stale | WaitOutcome::Woke => {
                (Phase::WaitingLoad { mode }, Output::Load(STATE_WORD))
            }
            WaitOutcome::Cancel => (Phase::CancellingLoad, Output::Load(STATE_WORD)),
        },
        (Phase::WaitingLoad { mode }, Input::Number(value)) => {
            if LockState::decode(value).is_holder(id) {
                (Phase::Holding(mode), Output::Done)
            } else {
                (
                    Phase::Waiting { mode },
                    Output::Wait {
                        word: STATE_WORD,
                        expected: value,
                    },
                )
            }
        }
        (Phase::CancellingLoad, Input::Number(value)) => {
            let (next, woke_any) = LockState::decode(value).cancel_thread(id);
            (
                Phase::CancellingCas {
                    expected: value,
                    woke_any,
                },
                Output::Cas {
                    word: STATE_WORD,
                    old: value,
                    new: next.encode(),
                },
            )
        }
        (Phase::CancellingCas { expected, woke_any }, Input::Number(seen)) => {
            if seen == expected {
                if woke_any {
                    (
                        Phase::CancellingWake,
                        Output::Wake {
                            word: STATE_WORD,
                            count: MAX_THREADS,
                        },
                    )
                } else {
                    (Phase::Idle, Output::GaveUp)
                }
            } else {
                let (next, next_woke) = LockState::decode(seen).cancel_thread(id);
                (
                    Phase::CancellingCas {
                        expected: seen,
                        woke_any: next_woke,
                    },
                    Output::Cas {
                        word: STATE_WORD,
                        old: seen,
                        new: next.encode(),
                    },
                )
            }
        }
        (Phase::CancellingWake, Input::Number(_)) => (Phase::Idle, Output::GaveUp),
        (Phase::Holding(mode), Input::Unlock) => {
            let solo = LockState::solo(id, mode).encode();
            (
                Phase::UnlockingCas {
                    expected: solo,
                    woke_any: false,
                },
                Output::Cas {
                    word: STATE_WORD,
                    old: solo,
                    new: 0,
                },
            )
        }
        (Phase::UnlockingCas { expected, woke_any }, Input::Number(seen)) => {
            if seen == expected {
                if woke_any {
                    (
                        Phase::UnlockingWake,
                        Output::Wake {
                            word: STATE_WORD,
                            count: MAX_THREADS,
                        },
                    )
                } else {
                    (Phase::Idle, Output::Done)
                }
            } else {
                let (next, next_woke) = LockState::decode(seen).release_holder(id);
                (
                    Phase::UnlockingCas {
                        expected: seen,
                        woke_any: next_woke,
                    },
                    Output::Cas {
                        word: STATE_WORD,
                        old: seen,
                        new: next.encode(),
                    },
                )
            }
        }
        (Phase::UnlockingWake, Input::Number(_)) => (Phase::Idle, Output::Done),
        (current, _) => (current, Output::Done),
    }
}

fn start_acquire(id: ThreadId, mode: LockMode) -> (Phase, Output) {
    let next = LockState::solo(id, mode).encode();
    (
        Phase::Acquiring { mode, expected: 0 },
        Output::Cas {
            word: STATE_WORD,
            old: 0,
            new: next,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::{AcquireOutcome, LockMode, LockState, ThreadId, ThreadSet, WaitQueue, Waiter};

    const ALL_THREADS: [ThreadId; 6] = [
        ThreadId::T1,
        ThreadId::T2,
        ThreadId::T3,
        ThreadId::T4,
        ThreadId::T5,
        ThreadId::T6,
    ];

    #[test]
    fn thread_id_and_set_roundtrips() {
        for id in ALL_THREADS {
            assert_eq!(ThreadId::from_code(id.code()), Some(id));
            assert_eq!(ThreadId::parse(&id.code().to_string()), Some(id));
            let set = ThreadSet::singleton(id);
            assert!(set.contains(id));
            assert_eq!(set.single_thread(), Some(id));
            assert!(set.remove(id).is_empty());
        }
        assert_eq!(ThreadId::from_code(0), None);
        assert_eq!(ThreadId::from_code(7), None);
    }

    #[test]
    fn lock_state_encode_decode_full_six_thread_capacity() {
        assert_eq!(LockState::decode(LockState::Free.encode()), LockState::Free);

        let full_queue = WaitQueue::EMPTY
            .push(Waiter {
                thread: ThreadId::T2,
                mode: LockMode::Write,
            })
            .push(Waiter {
                thread: ThreadId::T3,
                mode: LockMode::Read,
            })
            .push(Waiter {
                thread: ThreadId::T4,
                mode: LockMode::Write,
            })
            .push(Waiter {
                thread: ThreadId::T5,
                mode: LockMode::Read,
            })
            .push(Waiter {
                thread: ThreadId::T6,
                mode: LockMode::Write,
            });

        let write_state = LockState::WriteHeld {
            holder: ThreadId::T1,
            queue: full_queue,
        };
        assert_eq!(LockState::decode(write_state.encode()), write_state);

        let read_state = LockState::ReadHeld {
            readers: ThreadSet::singleton(ThreadId::T1),
            queue: full_queue,
        };
        assert_eq!(LockState::decode(read_state.encode()), read_state);

        let all_readers = ALL_THREADS
            .into_iter()
            .fold(ThreadSet::EMPTY, ThreadSet::insert);
        let all_read_state = LockState::ReadHeld {
            readers: all_readers,
            queue: WaitQueue::EMPTY,
        };
        assert_eq!(LockState::decode(all_read_state.encode()), all_read_state);
    }

    #[test]
    fn cancel_middle_writer_promotes_only_exposed_leading_readers() {
        let mut state = LockState::Free;
        let (next, out) = state.try_acquire(ThreadId::T1, LockMode::Read);
        assert_eq!(out, AcquireOutcome::Granted);
        state = next;

        for (id, mode) in [
            (ThreadId::T2, LockMode::Write),
            (ThreadId::T3, LockMode::Read),
            (ThreadId::T4, LockMode::Read),
            (ThreadId::T5, LockMode::Write),
            (ThreadId::T6, LockMode::Read),
        ] {
            let (next_state, outcome) = state.try_acquire(id, mode);
            assert_eq!(outcome, AcquireOutcome::Enqueued);
            state = next_state;
        }

        let (after_cancel, woke) = state.cancel_thread(ThreadId::T2);
        assert!(woke);
        assert!(after_cancel.is_holder(ThreadId::T1));
        assert!(after_cancel.is_holder(ThreadId::T3));
        assert!(after_cancel.is_holder(ThreadId::T4));
        assert!(!after_cancel.is_holder(ThreadId::T5));
        assert!(!after_cancel.is_holder(ThreadId::T6));
        assert_eq!(LockState::decode(after_cancel.encode()), after_cancel);
    }
}
