use crate::memory::{Memory, Word};
use crate::record::{Op, Queue, Record, Seq, ThreadId, Value};

const FRONTIER: Word = Word(0);
const CELL_BASE: u32 = 1;
const ERROR: &str = "error";

#[derive(Clone, Copy, Debug)]
struct Session {
    thread: ThreadId,
    done: u32,
}

enum Request {
    Start(ThreadId),
    Put(Value),
    Take,
}

fn parse(line: &str) -> Option<Request> {
    let parts: Vec<&str> = line.split_whitespace().collect();
    match parts.as_slice() {
        ["start", thread, _] => Some(Request::Start(ThreadId::new(thread.parse().ok()?)?)),
        ["put", value] => Some(Request::Put(Value::new(value.parse().ok()?)?)),
        ["take"] => Some(Request::Take),
        _ => None,
    }
}

#[derive(Debug, Default)]
pub struct Machine {
    session: Option<Session>,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer<M: Memory>(&mut self, memory: &mut M, line: &str) -> String {
        match parse(line) {
            Some(Request::Start(thread)) => match start(memory, thread) {
                Some((done, last)) => {
                    self.session = Some(Session { thread, done });
                    format!("ready {done} {last}")
                }
                None => ERROR.to_owned(),
            },
            Some(Request::Put(value)) => match self.perform(memory, Op::Put(value)) {
                Some(_) => "done".to_owned(),
                None => ERROR.to_owned(),
            },
            Some(Request::Take) => match self.perform(memory, Op::Take) {
                Some(value) => format!("done {value}"),
                None => ERROR.to_owned(),
            },
            None => ERROR.to_owned(),
        }
    }

    fn perform<M: Memory>(&mut self, memory: &mut M, op: Op) -> Option<u32> {
        let session = self.session?;
        let seq = Seq::new(session.done.checked_add(1)?)?;
        let record = Record {
            thread: session.thread,
            seq,
            op,
        };
        let index = append(memory, record.encode())?;
        let mut queue = Queue::default();
        replay(memory, index, &mut queue)?;
        let answer = queue.apply(op);
        self.session = Some(Session {
            thread: session.thread,
            done: session.done.checked_add(1)?,
        });
        Some(answer)
    }
}

fn cell(index: u32) -> Option<Word> {
    index.checked_add(CELL_BASE).and_then(Word::new)
}

fn advance<M: Memory>(memory: &mut M, frontier: u32) {
    let next = frontier.saturating_add(1);
    if memory.cas(FRONTIER, frontier, next) == frontier {
        memory.save(FRONTIER);
    }
}

fn sync<M: Memory>(memory: &mut M) -> Option<u32> {
    loop {
        let frontier = memory.load(FRONTIER);
        let word = cell(frontier)?;
        if memory.load(word) == 0 {
            memory.save(word);
            memory.save(FRONTIER);
            return Some(frontier);
        }
        memory.save(word);
        advance(memory, frontier);
    }
}

fn append<M: Memory>(memory: &mut M, bits: u32) -> Option<u32> {
    loop {
        let frontier = memory.load(FRONTIER);
        let word = cell(frontier)?;
        if memory.load(word) == 0 {
            if memory.cas(word, 0, bits) == 0 {
                memory.save(word);
                advance(memory, frontier);
                return Some(frontier);
            }
        } else {
            memory.save(word);
            advance(memory, frontier);
        }
    }
}

fn read<M: Memory>(memory: &mut M, index: u32) -> Option<Record> {
    Record::decode(memory.load(cell(index)?))
}

fn replay<M: Memory>(memory: &mut M, end: u32, queue: &mut Queue) -> Option<()> {
    for index in 0..end {
        queue.apply(read(memory, index)?.op);
    }
    Some(())
}

fn start<M: Memory>(memory: &mut M, thread: ThreadId) -> Option<(u32, u32)> {
    let end = sync(memory)?;
    let mut queue = Queue::default();
    let mut done = 0;
    let mut last = 0;
    for index in 0..end {
        let record = read(memory, index)?;
        let answer = queue.apply(record.op);
        if record.thread == thread {
            done += 1;
            last = answer;
        }
    }
    Some((done, last))
}
