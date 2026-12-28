#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Mode {
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Op {
    Load(u32),
    Store(u32, u32),
    Cas(u32, u32, u32),
    Wait(u32, u32),
    Wake(u32, u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Reply {
    Word(u32),
    Ack,
    Stale,
    Woke,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Request {
    LockRead,
    LockWrite,
    Unlock,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Outcome {
    Held(Mode),
    GaveUp,
    Released,
}

struct Pause(Op);

type Step<T> = Result<T, Pause>;

const GUARD: u32 = 0;
const STATE: u32 = 1;
const READER: u32 = 1;
const READERS_MASK: u32 = 7;
const WRITER: u32 = 8;
const WRITERS_MASK: u32 = 0x38;
const TICKET: u32 = 64;
const THREADS: u32 = 6;

const IDLE: u32 = 0;
const WAIT_READ: u32 = 1;
const WAIT_WRITE: u32 = 2;
const HOLD_READ: u32 = 3;
const HOLD_WRITE: u32 = 4;
const CANCELLED: u32 = 5;

fn slot_word(tid: u32) -> u32 {
    tid + 1
}

fn encode(ticket: u32, status: u32) -> u32 {
    (ticket << 3) | status
}

fn status_of(word: u32) -> u32 {
    word & 7
}

fn ticket_of(word: u32) -> u32 {
    word >> 3
}

struct Ctx<'a> {
    tid: u32,
    replies: &'a [Reply],
    cursor: usize,
}

fn word_of(reply: Reply) -> u32 {
    match reply {
        Reply::Word(value) => value,
        Reply::Ack | Reply::Stale | Reply::Woke | Reply::Cancel => 0,
    }
}

impl Ctx<'_> {
    fn exec(&mut self, op: Op) -> Step<Reply> {
        match self.replies.get(self.cursor).copied() {
            Some(reply) => {
                self.cursor += 1;
                Ok(reply)
            }
            None => Err(Pause(op)),
        }
    }

    fn load(&mut self, word: u32) -> Step<u32> {
        Ok(word_of(self.exec(Op::Load(word))?))
    }

    fn store(&mut self, word: u32, value: u32) -> Step<()> {
        self.exec(Op::Store(word, value))?;
        Ok(())
    }

    fn cas(&mut self, word: u32, old: u32, new: u32) -> Step<u32> {
        Ok(word_of(self.exec(Op::Cas(word, old, new))?))
    }

    fn wake(&mut self, word: u32, count: u32) -> Step<()> {
        self.exec(Op::Wake(word, count))?;
        Ok(())
    }

    fn wait(&mut self, word: u32, value: u32) -> Step<Reply> {
        self.exec(Op::Wait(word, value))
    }
}

enum Got {
    Held,
    Cancelled,
}

fn acquire_guard(c: &mut Ctx) -> Step<Got> {
    loop {
        let current = c.load(GUARD)?;
        if current & 1 == 0 {
            if c.cas(GUARD, current, current | 1)? == current {
                return Ok(Got::Held);
            }
            continue;
        }
        if c.cas(GUARD, current, current.wrapping_add(2))? != current {
            continue;
        }
        let reply = c.wait(GUARD, current.wrapping_add(2))?;
        let before = update(c, GUARD, |g| g.wrapping_sub(2))?;
        let left = before.wrapping_sub(2);
        if left & 1 == 0 && left > 1 {
            c.wake(GUARD, 1)?;
        }
        if reply == Reply::Cancel {
            return Ok(Got::Cancelled);
        }
    }
}

fn acquire_guard_blocking(c: &mut Ctx) -> Step<()> {
    loop {
        if let Got::Held = acquire_guard(c)? {
            return Ok(());
        }
    }
}

fn release_guard(c: &mut Ctx) -> Step<()> {
    let before = update(c, GUARD, |g| g & !1)?;
    if before > 1 {
        c.wake(GUARD, 1)?;
    }
    Ok(())
}

fn update(c: &mut Ctx, word: u32, change: fn(u32) -> u32) -> Step<u32> {
    let mut current = c.load(word)?;
    loop {
        let seen = c.cas(word, current, change(current))?;
        if seen == current {
            return Ok(current);
        }
        current = seen;
    }
}

#[derive(Clone, Copy)]
struct Entry {
    tid: u32,
    word: u32,
}

fn scan(c: &mut Ctx) -> Step<Vec<Entry>> {
    let mut entries = Vec::new();
    for tid in 1..=THREADS {
        let word = c.load(slot_word(tid))?;
        entries.push(Entry { tid, word });
    }
    Ok(entries)
}

fn settle(c: &mut Ctx) -> Step<()> {
    let entries = scan(c)?;
    let state = c.load(STATE)?;
    let mut readers = state & READERS_MASK;
    let mut writer_held = entries.iter().any(|e| status_of(e.word) == HOLD_WRITE);
    let mut waiting: Vec<Entry> = entries
        .into_iter()
        .filter(|e| matches!(status_of(e.word), WAIT_READ | WAIT_WRITE))
        .collect();
    waiting.sort_by_key(|e| ticket_of(e.word));
    let mut earlier_waiter = false;
    let mut earlier_writer = false;
    for e in waiting {
        let is_read = status_of(e.word) == WAIT_READ;
        let ticket = ticket_of(e.word);
        let grantable = if is_read {
            !writer_held && !earlier_writer
        } else {
            readers == 0 && !writer_held && !earlier_waiter
        };
        if !grantable {
            earlier_waiter = true;
            earlier_writer |= !is_read;
            continue;
        }
        let new_status = if is_read { HOLD_READ } else { HOLD_WRITE };
        if is_read {
            update(c, STATE, |s| s.wrapping_add(READER))?;
        }
        let seen = c.cas(slot_word(e.tid), e.word, encode(ticket, new_status))?;
        if seen != e.word {
            if is_read {
                update(c, STATE, |s| s.wrapping_sub(READER))?;
            }
            continue;
        }
        if is_read {
            readers += 1;
        } else {
            writer_held = true;
        }
        if e.tid != c.tid {
            c.wake(slot_word(e.tid), 1)?;
        }
    }
    Ok(())
}

fn guard_section(c: &mut Ctx, mode: Mode, registered: u32) -> Step<Option<Outcome>> {
    if let Got::Cancelled = acquire_guard(c)? {
        return Ok(Some(cancel(c, mode, registered)?));
    }
    settle(c)?;
    release_guard(c)?;
    Ok(None)
}

fn cancel(c: &mut Ctx, mode: Mode, registered: u32) -> Step<Outcome> {
    let own = slot_word(c.tid);
    if c.cas(own, registered, CANCELLED)? != registered {
        return Ok(Outcome::Held(mode));
    }
    if mode == Mode::Write {
        update(c, STATE, |s| s.wrapping_sub(WRITER))?;
        for tid in 1..=THREADS {
            if tid != c.tid {
                c.wake(slot_word(tid), 1)?;
            }
        }
    }
    Ok(Outcome::GaveUp)
}

fn wait_granted(c: &mut Ctx, mode: Mode, registered: u32) -> Step<Outcome> {
    if let Some(outcome) = guard_section(c, mode, registered)? {
        return Ok(outcome);
    }
    loop {
        let own = slot_word(c.tid);
        let word = c.load(own)?;
        match status_of(word) {
            HOLD_READ | HOLD_WRITE => return Ok(Outcome::Held(mode)),
            WAIT_READ | WAIT_WRITE => {}
            _ => return Ok(Outcome::GaveUp),
        }
        match c.wait(own, word)? {
            Reply::Stale | Reply::Word(_) | Reply::Ack => {}
            Reply::Woke => {
                if let Some(outcome) = guard_section(c, mode, word)? {
                    return Ok(outcome);
                }
            }
            Reply::Cancel => return cancel(c, mode, word),
        }
    }
}

fn lock_read(c: &mut Ctx) -> Step<Outcome> {
    let mut current = c.load(STATE)?;
    while current & WRITERS_MASK == 0 {
        let seen = c.cas(STATE, current, current.wrapping_add(READER))?;
        if seen == current {
            return Ok(Outcome::Held(Mode::Read));
        }
        current = seen;
    }
    let before = update(c, STATE, |s| s.wrapping_add(TICKET))?;
    let registered = encode(before / TICKET, WAIT_READ);
    c.store(slot_word(c.tid), registered)?;
    wait_granted(c, Mode::Read, registered)
}

fn lock_write(c: &mut Ctx) -> Step<Outcome> {
    let before = update(c, STATE, |s| s.wrapping_add(TICKET + WRITER))?;
    let registered = encode(before / TICKET, WAIT_WRITE);
    c.store(slot_word(c.tid), registered)?;
    wait_granted(c, Mode::Write, registered)
}

fn unlock(c: &mut Ctx, mode: Mode) -> Step<Outcome> {
    if mode == Mode::Read {
        let mut current = c.load(STATE)?;
        while current & WRITERS_MASK == 0 {
            let seen = c.cas(STATE, current, current.wrapping_sub(READER))?;
            if seen == current {
                return Ok(Outcome::Released);
            }
            current = seen;
        }
    }
    if mode == Mode::Write {
        update(c, STATE, |s| s.wrapping_sub(WRITER))?;
    }
    acquire_guard_blocking(c)?;
    c.store(slot_word(c.tid), IDLE)?;
    if mode == Mode::Read {
        update(c, STATE, |s| s.wrapping_sub(READER))?;
    }
    settle(c)?;
    release_guard(c)?;
    Ok(Outcome::Released)
}

fn parse_reply(op: Op, line: &str) -> Reply {
    match op {
        Op::Load(_) | Op::Cas(..) | Op::Wake(..) => Reply::Word(line.parse().unwrap_or(0)),
        Op::Store(..) => Reply::Ack,
        Op::Wait(..) => match line {
            "stale" => Reply::Stale,
            "cancel" => Reply::Cancel,
            _ => Reply::Woke,
        },
    }
}

fn format_op(op: Op) -> String {
    match op {
        Op::Load(word) => format!("load {word}"),
        Op::Store(word, value) => format!("store {word} {value}"),
        Op::Cas(word, old, new) => format!("cas {word} {old} {new}"),
        Op::Wait(word, value) => format!("wait {word} {value}"),
        Op::Wake(word, count) => format!("wake {word} {count}"),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Machine {
    tid: u32,
    held: Option<Mode>,
    request: Option<Request>,
    replies: Vec<Reply>,
    pending: Option<Op>,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        if self.request.is_some() {
            if let Some(op) = self.pending.take() {
                self.replies.push(parse_reply(op, line));
            }
            return self.drive();
        }
        let mut words = line.split_whitespace();
        match words.next() {
            Some("thread") => {
                self.tid = words.next().and_then(|t| t.parse().ok()).unwrap_or(1);
                "ok".to_owned()
            }
            Some("lock_read") => self.begin(Request::LockRead),
            Some("lock_write") => self.begin(Request::LockWrite),
            Some("unlock") => self.begin(Request::Unlock),
            _ => "-".to_owned(),
        }
    }

    fn begin(&mut self, request: Request) -> String {
        self.request = Some(request);
        self.replies.clear();
        self.pending = None;
        self.drive()
    }

    fn drive(&mut self) -> String {
        let Some(request) = self.request else {
            return "-".to_owned();
        };
        let result = {
            let mut ctx = Ctx {
                tid: self.tid,
                replies: &self.replies,
                cursor: 0,
            };
            match request {
                Request::LockRead => lock_read(&mut ctx),
                Request::LockWrite => lock_write(&mut ctx),
                Request::Unlock => match self.held {
                    Some(mode) => unlock(&mut ctx, mode),
                    None => Ok(Outcome::Released),
                },
            }
        };
        match result {
            Err(Pause(op)) => {
                self.pending = Some(op);
                format_op(op)
            }
            Ok(outcome) => {
                self.request = None;
                self.replies.clear();
                match outcome {
                    Outcome::Held(mode) => {
                        self.held = Some(mode);
                        "done".to_owned()
                    }
                    Outcome::Released => {
                        self.held = None;
                        "done".to_owned()
                    }
                    Outcome::GaveUp => {
                        self.held = None;
                        "gave_up".to_owned()
                    }
                }
            }
        }
    }
}
