use std::collections::{HashSet, VecDeque};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use solution::{Address, Machine, Memory};

pub const WORDS: usize = 1024;
pub const PUTS_PER_THREAD: u32 = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Load(u32),
    Store(u32, u32),
    Cas(u32, u32, u32),
    Save(u32),
}

#[derive(Clone, Debug)]
struct Cell {
    now: u32,
    saved: u32,
    since: Vec<u32>,
}

#[derive(Debug)]
pub struct World {
    cells: Vec<Cell>,
}

impl World {
    pub fn new() -> Self {
        let cell = Cell {
            now: 0,
            saved: 0,
            since: Vec::new(),
        };
        Self {
            cells: vec![cell; WORDS],
        }
    }

    fn write(&mut self, at: u32, word: u32) {
        let cell = &mut self.cells[usize::try_from(at).unwrap_or(0)];
        cell.now = word;
        cell.since.push(word);
    }

    pub fn apply(&mut self, op: Op) -> u32 {
        match op {
            Op::Load(at) => self.cells[usize::try_from(at).unwrap_or(0)].now,
            Op::Store(at, word) => {
                self.write(at, word);
                0
            }
            Op::Cas(at, expected, new) => {
                let seen = self.cells[usize::try_from(at).unwrap_or(0)].now;
                if seen == expected {
                    self.write(at, new);
                }
                seen
            }
            Op::Save(at) => {
                let cell = &mut self.cells[usize::try_from(at).unwrap_or(0)];
                cell.saved = cell.now;
                cell.since.clear();
                0
            }
        }
    }

    pub fn crash(&mut self, choices: &[u8]) {
        for (word, cell) in self.cells.iter_mut().enumerate() {
            let byte = if choices.is_empty() {
                0
            } else {
                choices[word % choices.len()]
            };
            let options = 1 + cell.since.len();
            let pick = usize::from(byte) % options;
            cell.now = if pick == 0 {
                cell.saved
            } else {
                cell.since[pick - 1]
            };
        }
    }
}

enum Up {
    Op(Op),
    Answer(String),
}

enum Down {
    Line(String),
    Reply(u32),
}

fn power_failure() -> ! {
    std::panic::resume_unwind(Box::new("power failure"))
}

struct Link {
    up: Sender<Up>,
    down: Receiver<Down>,
}

impl Link {
    fn call(&mut self, op: Op) -> u32 {
        if self.up.send(Up::Op(op)).is_err() {
            power_failure();
        }
        match self.down.recv() {
            Ok(Down::Reply(word)) => word,
            Ok(Down::Line(_)) | Err(_) => power_failure(),
        }
    }
}

impl Memory for Link {
    fn load(&mut self, at: Address) -> u32 {
        self.call(Op::Load(at.index()))
    }

    fn store(&mut self, at: Address, word: u32) {
        self.call(Op::Store(at.index(), word));
    }

    fn cas(&mut self, at: Address, expected: u32, new: u32) -> u32 {
        self.call(Op::Cas(at.index(), expected, new))
    }

    fn save(&mut self, at: Address) {
        self.call(Op::Save(at.index()));
    }
}

fn spawn_process(up: Sender<Up>, down: Receiver<Down>) {
    thread::spawn(move || {
        let mut link = Link { up, down };
        let mut machine = Machine::new();
        while let Ok(Down::Line(line)) = link.down.recv() {
            let answer = machine.answer(&mut link, &line);
            if link.up.send(Up::Answer(answer)).is_err() {
                return;
            }
        }
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Req {
    Put,
    Take,
}

pub fn put_value(thread: usize, index: usize) -> u32 {
    let base = u32::try_from(thread).unwrap_or(0) * PUTS_PER_THREAD;
    1 + base + u32::try_from(index).unwrap_or(0)
}

#[derive(Clone, Copy, Debug)]
pub struct Record {
    pub kind: Req,
    pub value: u32,
    pub answer: u32,
    pub invoke: u64,
    pub response: u64,
}

#[derive(Clone, Copy, Debug)]
struct Flight {
    kind: Req,
    value: u32,
    invoke: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Fresh,
    Idle,
    Waiting(Op),
}

struct Proc {
    up: Receiver<Up>,
    down: Sender<Down>,
    phase: Phase,
    starting: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Solo {
    pub steps: u64,
    pub saves: u64,
    pub starting: bool,
}

pub struct Sim {
    threads: usize,
    pub world: World,
    scripts: Vec<Vec<Req>>,
    counts: Vec<usize>,
    flights: Vec<Option<Flight>>,
    pub records: Vec<Record>,
    procs: Vec<Proc>,
    clock: u64,
    pub saves: u64,
    pub steps: u64,
}

fn fail(message: &str) -> ! {
    std::panic::panic_any(message.to_owned())
}

impl Sim {
    pub fn new(scripts: Vec<Vec<Req>>) -> Self {
        let threads = scripts.len();
        Self {
            threads,
            world: World::new(),
            scripts,
            counts: vec![0; threads],
            flights: vec![None; threads],
            records: Vec::new(),
            procs: Vec::new(),
            clock: 0,
            saves: 0,
            steps: 0,
        }
    }

    pub fn start_epoch(&mut self) {
        self.procs.clear();
        for _ in 0..self.threads {
            let (up_tx, up_rx) = channel();
            let (down_tx, down_rx) = channel();
            spawn_process(up_tx, down_rx);
            self.procs.push(Proc {
                up: up_rx,
                down: down_tx,
                phase: Phase::Fresh,
                starting: true,
            });
        }
    }

    pub fn crash(&mut self, choices: &[u8]) {
        self.procs.clear();
        self.world.crash(choices);
        self.clock += 1;
    }

    fn next_line(&self, thread: usize) -> Option<String> {
        match self.procs.get(thread)?.phase {
            Phase::Fresh => Some(format!("start {thread} {}", self.threads)),
            Phase::Idle => {
                let count = self.counts[thread];
                match self.scripts[thread].get(count)? {
                    Req::Put => Some(format!("put {}", put_value(thread, count))),
                    Req::Take => Some("take".to_owned()),
                }
            }
            Phase::Waiting(_) => None,
        }
    }

    fn can_step(&self, thread: usize) -> bool {
        match self.procs.get(thread).map(|process| process.phase) {
            Some(Phase::Waiting(_)) => true,
            Some(Phase::Fresh | Phase::Idle) => self.next_line(thread).is_some(),
            None => false,
        }
    }

    pub fn ready_threads(&self) -> Vec<usize> {
        (0..self.procs.len())
            .filter(|&thread| self.can_step(thread))
            .collect()
    }

    pub fn burst(&mut self, selector: usize, length: usize) -> bool {
        let ready = self.ready_threads();
        let Some(&thread) = ready.get(selector % ready.len().max(1)) else {
            return false;
        };
        for _ in 0..length {
            if !self.can_step(thread) {
                break;
            }
            match self.procs[thread].phase {
                Phase::Waiting(op) => self.execute(thread, op),
                Phase::Fresh | Phase::Idle => self.deliver(thread),
            }
        }
        true
    }

    pub fn step(&mut self, selector: usize) -> bool {
        let ready = self.ready_threads();
        let Some(&thread) = ready.get(selector % ready.len().max(1)) else {
            return false;
        };
        match self.procs[thread].phase {
            Phase::Waiting(op) => self.execute(thread, op),
            Phase::Fresh | Phase::Idle => self.deliver(thread),
        }
        true
    }

    fn deliver(&mut self, thread: usize) {
        self.clock += 1;
        let Some(line) = self.next_line(thread) else {
            fail("deliver without a line");
        };
        let starting = self.procs[thread].phase == Phase::Fresh;
        self.procs[thread].starting = starting;
        if !starting {
            let count = self.counts[thread];
            let kind = self.scripts[thread][count];
            let value = put_value(thread, count);
            if self.flights[thread].is_some() {
                fail("a request is already in flight");
            }
            self.flights[thread] = Some(Flight {
                kind,
                value,
                invoke: self.clock,
            });
        }
        if self.procs[thread].down.send(Down::Line(line)).is_err() {
            fail("process vanished");
        }
        self.await_up(thread);
    }

    fn execute(&mut self, thread: usize, op: Op) {
        self.clock += 1;
        self.steps += 1;
        if matches!(op, Op::Save(_)) {
            self.saves += 1;
        }
        let reply = self.world.apply(op);
        if self.procs[thread].down.send(Down::Reply(reply)).is_err() {
            fail("process vanished");
        }
        self.await_up(thread);
    }

    fn await_up(&mut self, thread: usize) {
        match self.procs[thread].up.recv() {
            Ok(Up::Op(op)) => self.procs[thread].phase = Phase::Waiting(op),
            Ok(Up::Answer(answer)) => {
                self.answered(thread, &answer);
                self.procs[thread].phase = Phase::Idle;
            }
            Err(_) => fail("process died"),
        }
    }

    fn answered(&mut self, thread: usize, answer: &str) {
        let now = self.clock;
        let parts: Vec<&str> = answer.split_whitespace().collect();
        match parts.as_slice() {
            ["ready", count, last] => {
                let (Ok(count), Ok(last)) = (count.parse::<usize>(), last.parse::<u32>()) else {
                    fail("bad ready line");
                };
                let flight = self.flights[thread].take();
                let done = self.counts[thread];
                match flight {
                    Some(flight) if count == done + 1 => {
                        if flight.kind == Req::Put && last != 0 {
                            fail("ready reports a non-zero result for a put");
                        }
                        self.records.push(Record {
                            kind: flight.kind,
                            value: flight.value,
                            answer: last,
                            invoke: flight.invoke,
                            response: now,
                        });
                        self.counts[thread] = count;
                    }
                    _ if count == done => {}
                    _ => fail("ready count does not match the requests"),
                }
            }
            ["done"] => self.completed(thread, Req::Put, 0, now),
            ["done", value] => {
                let Ok(value) = value.parse::<u32>() else {
                    fail("bad take answer");
                };
                self.completed(thread, Req::Take, value, now);
            }
            _ => fail("unexpected answer"),
        }
    }

    fn completed(&mut self, thread: usize, kind: Req, answer: u32, now: u64) {
        let Some(flight) = self.flights[thread].take() else {
            fail("answer without a request");
        };
        if flight.kind != kind {
            fail("answer of the wrong kind");
        }
        self.records.push(Record {
            kind,
            value: flight.value,
            answer,
            invoke: flight.invoke,
            response: now,
        });
        self.counts[thread] += 1;
    }

    pub fn finished(&self) -> bool {
        (0..self.threads).all(|thread| {
            self.counts[thread] == self.scripts[thread].len() && self.flights[thread].is_none()
        })
    }

    pub fn run_to_completion(&mut self) {
        let mut rounds = 0_u32;
        while self.step(0) {
            rounds += 1;
            if rounds > 1_000_000 {
                fail("the schedule does not end");
            }
        }
    }

    pub fn solo(&mut self, thread: usize) -> Solo {
        if !self.can_step(thread) {
            fail("solo thread has nothing to do");
        }
        let steps_before = self.steps;
        let saves_before = self.saves;
        if !matches!(self.procs[thread].phase, Phase::Waiting(_)) {
            self.deliver(thread);
        }
        while let Phase::Waiting(op) = self.procs[thread].phase {
            self.execute(thread, op);
        }
        Solo {
            steps: self.steps - steps_before,
            saves: self.saves - saves_before,
            starting: self.procs[thread].starting,
        }
    }

    pub fn append(&mut self, thread: usize, extra: &[Req]) {
        let Some(script) = self.scripts.get_mut(thread) else {
            fail("no such thread");
        };
        script.extend_from_slice(extra);
    }
}

pub fn linearizable(records: &[Record]) -> bool {
    if records.len() > 128 {
        fail("too many records for the checker");
    }
    let mut memo = HashSet::new();
    search(records, 0, &mut VecDeque::new(), &mut memo)
}

fn search(
    records: &[Record],
    done: u128,
    queue: &mut VecDeque<u32>,
    memo: &mut HashSet<(u128, Vec<u32>)>,
) -> bool {
    let all = if records.len() == 128 {
        u128::MAX
    } else {
        (1_u128 << records.len()) - 1
    };
    if done == all {
        return true;
    }
    let key = (done, queue.iter().copied().collect::<Vec<u32>>());
    if memo.contains(&key) {
        return false;
    }
    for (index, record) in records.iter().enumerate() {
        let bit = 1_u128 << index;
        if done & bit != 0 {
            continue;
        }
        let blocked = records.iter().enumerate().any(|(other, earlier)| {
            done & (1_u128 << other) == 0 && other != index && earlier.response < record.invoke
        });
        if blocked {
            continue;
        }
        let next = done | bit;
        match record.kind {
            Req::Put => {
                queue.push_back(record.value);
                if search(records, next, queue, memo) {
                    return true;
                }
                queue.pop_back();
            }
            Req::Take if record.answer == 0 => {
                if queue.is_empty() && search(records, next, queue, memo) {
                    return true;
                }
            }
            Req::Take => {
                if queue.front() == Some(&record.answer) {
                    let front = queue.pop_front();
                    if search(records, next, queue, memo) {
                        return true;
                    }
                    if let Some(front) = front {
                        queue.push_front(front);
                    }
                }
            }
        }
    }
    memo.insert(key);
    false
}
