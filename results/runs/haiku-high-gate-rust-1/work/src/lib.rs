use std::collections::VecDeque;

const STATE: u8 = 0;
const SLOTS: u32 = 6;
const SLOT_BITS: u32 = 4;
const QUEUE_SHIFT: u32 = 4;
const WRITER_BIT: u32 = 0b1000;
const ID_MASK: u32 = 0b111;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Kind {
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Waiter {
    id: u8,
    kind: Kind,
}

impl Waiter {
    fn code(self) -> u32 {
        let kind_bit = match self.kind {
            Kind::Read => 0,
            Kind::Write => WRITER_BIT,
        };
        u32::from(self.id) | kind_bit
    }

    fn from_code(code: u32) -> Option<Self> {
        let id = u8::try_from(code & ID_MASK).ok().filter(|id| *id != 0)?;
        let kind = if code & WRITER_BIT != 0 {
            Kind::Write
        } else {
            Kind::Read
        };
        Some(Self { id, kind })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
struct State {
    readers: u8,
    writer: bool,
    queue: Vec<Waiter>,
}

impl State {
    fn unpack(word: u32) -> Self {
        let readers = u8::try_from(word & ID_MASK).unwrap_or(0);
        let writer = word & WRITER_BIT != 0;
        let mut queue = Vec::new();
        let mut shift = QUEUE_SHIFT;
        for _ in 0..SLOTS {
            match Waiter::from_code((word >> shift) & 0b1111) {
                Some(waiter) => queue.push(waiter),
                None => break,
            }
            shift += SLOT_BITS;
        }
        Self {
            readers,
            writer,
            queue,
        }
    }

    fn pack(&self) -> u32 {
        let writer_bit = if self.writer { WRITER_BIT } else { 0 };
        let mut word = u32::from(self.readers) | writer_bit;
        let mut shift = QUEUE_SHIFT;
        for waiter in &self.queue {
            word |= waiter.code() << shift;
            shift += SLOT_BITS;
        }
        word
    }

    fn can_take(&self, kind: Kind) -> bool {
        match kind {
            Kind::Read => !self.writer && self.queue.iter().all(|w| w.kind == Kind::Read),
            Kind::Write => !self.writer && self.readers == 0 && self.queue.is_empty(),
        }
    }

    fn admit(&mut self, kind: Kind) {
        match kind {
            Kind::Read => self.readers += 1,
            Kind::Write => self.writer = true,
        }
    }

    fn release(&mut self, kind: Kind) {
        match kind {
            Kind::Read => self.readers = self.readers.saturating_sub(1),
            Kind::Write => self.writer = false,
        }
    }

    fn grant(&mut self) -> Vec<u8> {
        let mut granted = Vec::new();
        while let Some(&head) = self.queue.first() {
            let free = match head.kind {
                Kind::Read => !self.writer,
                Kind::Write => !self.writer && self.readers == 0,
            };
            if !free {
                break;
            }
            self.admit(head.kind);
            self.queue.remove(0);
            granted.push(head.id);
        }
        granted
    }

    fn is_queued(&self, id: u8) -> bool {
        self.queue.iter().any(|w| w.id == id)
    }

    fn enqueue(&mut self, waiter: Waiter) {
        self.queue.push(waiter);
    }

    fn remove(&mut self, id: u8) {
        self.queue.retain(|w| w.id != id);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Op {
    Load(u8),
    Cas { word: u8, old: u32, new: u32 },
    Add { word: u8, delta: u32 },
    Wait { word: u8, value: u32 },
    Wake { word: u8, count: u8 },
    Done,
    GaveUp,
}

impl Op {
    fn render(self) -> String {
        match self {
            Self::Load(word) => format!("load {word}"),
            Self::Cas { word, old, new } => format!("cas {word} {old} {new}"),
            Self::Add { word, delta } => format!("add {word} {delta}"),
            Self::Wait { word, value } => format!("wait {word} {value}"),
            Self::Wake { word, count } => format!("wake {word} {count}"),
            Self::Done => "done".to_owned(),
            Self::GaveUp => "gave_up".to_owned(),
        }
    }

    fn ends_request(self) -> bool {
        matches!(self, Self::Done | Self::GaveUp)
    }
}

fn wake_ops(granted: &[u8]) -> Vec<Op> {
    granted
        .iter()
        .flat_map(|&id| {
            [
                Op::Add { word: id, delta: 1 },
                Op::Wake { word: id, count: 1 },
            ]
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Phase {
    Idle,
    Flush,
    Start(Kind),
    ReadGen(Kind),
    ReadState(Kind, u32),
    Take(Kind, u32),
    Enqueue(Kind, u32, u32),
    Sleep(Kind, u32),
    Recheck(Kind),
    Verify(Kind, u32),
    Abandon(Kind),
    Remove(Kind, u32),
    Unlock,
    Release(u32),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Machine {
    me: u8,
    held: Option<Kind>,
    phase: Phase,
    pending: VecDeque<Op>,
}

impl Default for Machine {
    fn default() -> Self {
        Self::new()
    }
}

fn value(line: &str) -> u32 {
    line.parse().unwrap_or(0)
}

impl Machine {
    pub fn new() -> Self {
        Self {
            me: 0,
            held: None,
            phase: Phase::Idle,
            pending: VecDeque::new(),
        }
    }

    pub fn answer(&mut self, line: &str) -> String {
        match self.phase {
            Phase::Idle => self.request(line),
            Phase::Flush => self.flush(),
            Phase::Start(kind) => self.start(kind, value(line)),
            Phase::ReadGen(kind) => self.read_gen(kind, value(line)),
            Phase::ReadState(kind, generation) => self.read_state(kind, generation, value(line)),
            Phase::Take(kind, old) => self.take_reply(kind, old, value(line)),
            Phase::Enqueue(kind, generation, old) => {
                self.enqueue_reply(kind, generation, old, value(line))
            }
            Phase::Sleep(kind, _) => self.sleep_reply(kind, line),
            Phase::Recheck(kind) => self.recheck(kind, value(line)),
            Phase::Verify(kind, generation) => self.verify(kind, generation, value(line)),
            Phase::Abandon(kind) => self.abandon(kind, value(line)),
            Phase::Remove(kind, old) => self.remove_reply(kind, old, value(line)),
            Phase::Unlock => self.unlock(value(line)),
            Phase::Release(old) => self.release_reply(old, value(line)),
        }
    }

    fn issue(&mut self, phase: Phase, op: Op) -> String {
        self.phase = phase;
        op.render()
    }

    fn finish(&mut self, op: Op) -> String {
        self.phase = Phase::Idle;
        op.render()
    }

    fn script(&mut self, ops: &[Op]) -> String {
        self.pending = ops.iter().copied().collect();
        self.phase = Phase::Flush;
        self.flush()
    }

    fn flush(&mut self) -> String {
        match self.pending.pop_front() {
            Some(op) => {
                self.phase = if op.ends_request() {
                    Phase::Idle
                } else {
                    Phase::Flush
                };
                op.render()
            }
            None => self.finish(Op::Done),
        }
    }

    fn cas_state(&mut self, phase: Phase, old: u32, next: &State) -> String {
        self.issue(
            phase,
            Op::Cas {
                word: STATE,
                old,
                new: next.pack(),
            },
        )
    }

    fn request(&mut self, line: &str) -> String {
        if let Some(id) = line.strip_prefix("thread ") {
            self.me = id.parse().unwrap_or(0);
            return self.finish(Op::Done);
        }
        match line {
            "lock_read" => self.issue(Phase::Start(Kind::Read), Op::Load(STATE)),
            "lock_write" => self.issue(Phase::Start(Kind::Write), Op::Load(STATE)),
            "unlock" => self.issue(Phase::Unlock, Op::Load(STATE)),
            _ => self.finish(Op::Done),
        }
    }

    fn start(&mut self, kind: Kind, seen: u32) -> String {
        let state = State::unpack(seen);
        if state.can_take(kind) {
            let mut next = state;
            next.admit(kind);
            self.cas_state(Phase::Take(kind, seen), seen, &next)
        } else {
            self.issue(Phase::ReadGen(kind), Op::Load(self.me))
        }
    }

    fn read_gen(&mut self, kind: Kind, generation: u32) -> String {
        self.issue(Phase::ReadState(kind, generation), Op::Load(STATE))
    }

    fn read_state(&mut self, kind: Kind, generation: u32, seen: u32) -> String {
        let state = State::unpack(seen);
        if state.can_take(kind) {
            let mut next = state;
            next.admit(kind);
            return self.cas_state(Phase::Take(kind, seen), seen, &next);
        }
        let mut next = state;
        next.enqueue(Waiter { id: self.me, kind });
        self.cas_state(Phase::Enqueue(kind, generation, seen), seen, &next)
    }

    fn take_reply(&mut self, kind: Kind, old: u32, seen: u32) -> String {
        if seen == old {
            self.held = Some(kind);
            self.finish(Op::Done)
        } else {
            self.issue(Phase::Start(kind), Op::Load(STATE))
        }
    }

    fn enqueue_reply(&mut self, kind: Kind, generation: u32, old: u32, seen: u32) -> String {
        if seen == old {
            self.issue(
                Phase::Sleep(kind, generation),
                Op::Wait {
                    word: self.me,
                    value: generation,
                },
            )
        } else {
            self.issue(Phase::Start(kind), Op::Load(STATE))
        }
    }

    fn sleep_reply(&mut self, kind: Kind, reply: &str) -> String {
        if reply == "cancel" {
            self.issue(Phase::Abandon(kind), Op::Load(STATE))
        } else {
            self.issue(Phase::Recheck(kind), Op::Load(self.me))
        }
    }

    fn recheck(&mut self, kind: Kind, generation: u32) -> String {
        self.issue(Phase::Verify(kind, generation), Op::Load(STATE))
    }

    fn verify(&mut self, kind: Kind, generation: u32, seen: u32) -> String {
        if State::unpack(seen).is_queued(self.me) {
            self.issue(
                Phase::Sleep(kind, generation),
                Op::Wait {
                    word: self.me,
                    value: generation,
                },
            )
        } else {
            self.held = Some(kind);
            self.finish(Op::Done)
        }
    }

    fn abandon(&mut self, kind: Kind, seen: u32) -> String {
        let state = State::unpack(seen);
        if !state.is_queued(self.me) {
            self.held = Some(kind);
            return self.finish(Op::Done);
        }
        let mut next = state;
        next.remove(self.me);
        next.grant();
        self.cas_state(Phase::Remove(kind, seen), seen, &next)
    }

    fn remove_reply(&mut self, kind: Kind, old: u32, seen: u32) -> String {
        if seen != old {
            return self.issue(Phase::Abandon(kind), Op::Load(STATE));
        }
        let mut next = State::unpack(old);
        next.remove(self.me);
        let mut ops = wake_ops(&next.grant());
        ops.push(Op::GaveUp);
        self.script(&ops)
    }

    fn unlock(&mut self, seen: u32) -> String {
        let Some(kind) = self.held else {
            return self.finish(Op::Done);
        };
        let mut next = State::unpack(seen);
        next.release(kind);
        next.grant();
        self.cas_state(Phase::Release(seen), seen, &next)
    }

    fn release_reply(&mut self, old: u32, seen: u32) -> String {
        if seen != old {
            return self.issue(Phase::Unlock, Op::Load(STATE));
        }
        let Some(kind) = self.held.take() else {
            return self.finish(Op::Done);
        };
        let mut next = State::unpack(old);
        next.release(kind);
        let mut ops = wake_ops(&next.grant());
        ops.push(Op::Done);
        self.script(&ops)
    }
}
