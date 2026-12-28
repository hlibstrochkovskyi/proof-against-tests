#![cfg(test)]

use proptest::prelude::*;
use solution::Machine;

#[derive(Clone, Copy, Debug)]
enum Op {
    Put(u32),
    Take,
}

impl Op {
    fn request(self) -> String {
        match self {
            Self::Put(value) => format!("put {value}"),
            Self::Take => "take".to_owned(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Access {
    Load,
    Store(u32),
    Cas(u32, u32),
    Add(u32),
    Save,
}

#[derive(Clone, Copy, Debug)]
enum Output {
    Memory(usize, Access),
    Ready(usize, u32),
    Done(Option<u32>),
}

impl Output {
    fn parse(line: &str) -> Self {
        let number = |s: &str| s.parse::<u32>().unwrap();
        let memory = |s: &str, action| Self::Memory(s.parse().unwrap(), action);
        match line.split(' ').collect::<Vec<_>>().as_slice() {
            ["load", slot] => memory(slot, Access::Load),
            ["store", slot, value] => memory(slot, Access::Store(number(value))),
            ["cas", slot, old, new] => memory(slot, Access::Cas(number(old), number(new))),
            ["add", slot, delta] => memory(slot, Access::Add(number(delta))),
            ["save", slot] => memory(slot, Access::Save),
            ["ready", count, last] => Self::Ready(count.parse().unwrap(), number(last)),
            ["done"] => Self::Done(None),
            ["done", value] => Self::Done(Some(number(value))),
            _ => panic!("invalid output {line:?}"),
        }
    }
}

#[derive(Clone, Debug)]
enum Survival {
    Saved,
    Latest,
    Individual(Vec<usize>),
}

#[derive(Clone, Debug, Default)]
struct Word {
    saved: u32,
    writes: Vec<u32>,
}

impl Word {
    fn load(&self) -> u32 {
        self.writes.last().copied().unwrap_or(self.saved)
    }

    fn execute(&mut self, action: Access) -> String {
        let seen = self.load();
        match action {
            Access::Load => (),
            Access::Store(value) => self.writes.push(value),
            Access::Cas(old, new) => {
                if seen == old {
                    self.writes.push(new);
                }
            }
            Access::Add(delta) => self.writes.push(seen.wrapping_add(delta)),
            Access::Save => {
                self.saved = seen;
                self.writes.clear();
            }
        }
        match action {
            Access::Store(_) | Access::Save => "ok".to_owned(),
            Access::Load | Access::Cas(..) | Access::Add(_) => seen.to_string(),
        }
    }

    fn crash(&mut self, slot: usize, survival: &Survival) {
        if self.writes.is_empty() {
            return;
        }
        self.saved = match survival {
            Survival::Saved => self.saved,
            Survival::Latest => self.load(),
            Survival::Individual(picks) => {
                match picks[slot % picks.len()] % (self.writes.len() + 1) {
                    0 => self.saved,
                    index => self.writes[index - 1],
                }
            }
        };
        self.writes.clear();
    }
}

#[derive(Clone, Copy, Debug)]
struct Effect {
    thread: usize,
    operation: Op,
    word: u32,
}

#[derive(Clone, Debug, Default)]
struct Oracle {
    effects: Vec<Effect>,
    required: usize,
}

impl Oracle {
    fn append(&mut self, slot: usize, effect: Effect) -> usize {
        assert_eq!(slot, self.effects.len(), "R1 out-of-order append");
        assert_ne!(effect.word, 0, "R1 empty append");
        self.effects.push(effect);
        slot
    }

    fn result(&self, slot: usize) -> Option<u32> {
        let mut puts = Vec::new();
        let mut head = 0;
        let mut reply = None;
        for effect in &self.effects[..=slot] {
            reply = match effect.operation {
                Op::Put(value) => {
                    puts.push(value);
                    None
                }
                Op::Take => {
                    let front = puts.get(head).copied();
                    head += usize::from(front.is_some());
                    Some(front.unwrap_or(0))
                }
            };
        }
        reply
    }

    fn done(&mut self, slot: usize, answer: Option<u32>) {
        assert_eq!(answer, self.result(slot), "R1 FIFO response");
        self.required = self.required.max(slot + 1);
    }

    fn ready(&self, thread: usize, count: usize, last: u32) {
        let mut own = self
            .effects
            .iter()
            .enumerate()
            .filter(|(_, e)| e.thread == thread);
        let expected = own.next_back().map_or((0, 0), |(slot, _)| {
            (1 + own.count(), self.result(slot).unwrap_or(0))
        });
        assert_eq!((count, last), expected, "R3 dishonest restart");
    }

    fn recover(&mut self, memory: &[Word]) {
        let kept = memory.iter().take_while(|word| word.load() != 0).count();
        assert!(kept >= self.required, "R2 lost committed prefix");
        assert!(kept <= self.effects.len(), "R2 phantom request");
        assert!(
            memory[kept..].iter().all(|word| word.load() == 0),
            "R2 hole in log"
        );
        self.effects.truncate(kept);
        for (slot, effect) in self.effects.iter().enumerate() {
            assert_eq!(memory[slot].load(), effect.word, "R2 corrupted request");
        }
        self.required = kept;
    }
}

#[derive(Clone, Copy, Debug, Default)]
enum Fault {
    #[default]
    None,
    EmptyTake,
    SaveWrongSlot,
    ForgetLast,
    Spin,
    RedundantSaves(u8),
}

#[derive(Clone, Default)]
struct Process {
    machine: Machine,
    fault: Fault,
}

impl Process {
    fn answer(&mut self, input: &str) -> Output {
        if let Fault::RedundantSaves(remaining) = &mut self.fault
            && input == "ok"
            && *remaining > 0
        {
            *remaining -= 1;
            return Output::Memory(0, Access::Save);
        }
        if matches!(self.fault, Fault::Spin) && input == "0" {
            return Output::Memory(0, Access::Load);
        }
        let output = Output::parse(&self.machine.answer(input));
        match (self.fault, output) {
            (Fault::EmptyTake, Output::Done(Some(_))) => Output::Done(Some(0)),
            (Fault::SaveWrongSlot, Output::Memory(slot, Access::Save)) => {
                Output::Memory(slot + 1, Access::Save)
            }
            (Fault::ForgetLast, Output::Ready(count, _)) => Output::Ready(count, 0),
            _ => output,
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Call {
    Start,
    Pending(Op),
    Appended(usize),
}

#[derive(Clone)]
enum Turn {
    Machine(String),
    Memory(usize, Access),
}

#[derive(Clone, Default)]
enum State {
    #[default]
    Stopped,
    Idle,
    Running(Call, Turn),
}

#[derive(Clone, Default)]
struct Thread {
    process: Process,
    requests: usize,
    state: State,
}

#[derive(Clone, Default)]
struct Solo {
    thread: Option<usize>,
    steps: usize,
    saves: usize,
}

impl Solo {
    fn check(&mut self, thread: usize, call: Call, access: Access) {
        if self.thread != Some(thread) {
            *self = Self {
                thread: Some(thread),
                ..Self::default()
            };
        }
        self.steps += 1;
        assert!(self.steps <= 3000, "R4 solo step limit");
        if matches!(access, Access::Save) && !matches!(call, Call::Start) {
            self.saves += 1;
            assert!(self.saves <= 10, "R5 solo save limit");
        }
    }
}

#[derive(Clone)]
struct World {
    memory: Vec<Word>,
    threads: Vec<Thread>,
    oracle: Oracle,
    solo: Solo,
}

impl World {
    fn new(n: usize) -> Self {
        Self {
            memory: vec![Word::default(); 1024],
            threads: vec![Thread::default(); n],
            oracle: Oracle::default(),
            solo: Solo::default(),
        }
    }

    fn crash(&mut self, survival: &Survival) {
        for (slot, word) in self.memory.iter_mut().enumerate() {
            word.crash(slot, survival);
        }
        self.oracle.recover(&self.memory);
        for thread in &mut self.threads {
            thread.process = Process::default();
            thread.state = State::Stopped;
        }
        self.solo = Solo::default();
    }

    fn step(&mut self, id: usize, op: Op) {
        let n = self.threads.len();
        let thread = &mut self.threads[id];
        let (call, turn) = match std::mem::take(&mut thread.state) {
            State::Stopped => (Call::Start, Turn::Machine(format!("start {id} {n}"))),
            State::Idle => {
                if thread.requests == 40 {
                    thread.state = State::Idle;
                    return;
                }
                thread.requests += 1;
                (Call::Pending(op), Turn::Machine(op.request()))
            }
            State::Running(call, turn) => (call, turn),
        };
        thread.state = match turn {
            Turn::Machine(input) => match (call, thread.process.answer(&input)) {
                (_, Output::Memory(slot, action)) => {
                    State::Running(call, Turn::Memory(slot, action))
                }
                (Call::Start, Output::Ready(count, last)) => {
                    self.oracle.ready(id, count, last);
                    State::Idle
                }
                (Call::Appended(slot), Output::Done(answer)) => {
                    self.oracle.done(slot, answer);
                    State::Idle
                }
                pair => panic!("R1 response outside its request {pair:?}"),
            },
            Turn::Memory(slot, action) => {
                self.solo.check(id, call, action);
                let reply = self.memory[slot].execute(action);
                let next = if let Access::Cas(old, word) = action
                    && reply == old.to_string()
                {
                    let Call::Pending(operation) = call else {
                        panic!("R1 unexpected linearization point")
                    };
                    Call::Appended(self.oracle.append(
                        slot,
                        Effect {
                            thread: id,
                            operation,
                            word,
                        },
                    ))
                } else {
                    call
                };
                State::Running(next, Turn::Machine(reply))
            }
        };
        if matches!(thread.state, State::Idle) {
            self.solo = Solo::default();
        }
    }

    fn run(&mut self, id: usize, op: Op, steps: usize) {
        for _ in 0..steps {
            self.step(id, op);
            if matches!(self.threads[id].state, State::Idle) {
                break;
            }
        }
    }

    fn finish(&mut self, id: usize) {
        if !matches!(self.threads[id].state, State::Idle) {
            self.run(id, Op::Take, usize::MAX);
        }
    }

    fn request(&mut self, id: usize, op: Op) {
        self.finish(id);
        assert!(self.threads[id].requests < 40);
        self.run(id, op, usize::MAX);
    }
}

#[derive(Debug)]
enum Act {
    Run(usize, Op, usize),
    Crash(Survival),
}

fn schedule() -> impl Strategy<Value = Vec<Act>> {
    let survival = prop_oneof![
        Just(Survival::Saved),
        Just(Survival::Latest),
        prop::collection::vec(0_usize..8, 1..=160).prop_map(Survival::Individual),
    ];
    let op = prop_oneof![
        4 => Just(Op::Take),
        2 => Just(Op::Put(1)),
        1 => Just(Op::Put(1_000_000)),
        3 => (1..=1_000_000_u32).prop_map(Op::Put),
    ];
    let steps = prop_oneof![Just(1), 1_usize..16, Just(usize::MAX)];
    let run = (0_usize..4, op, steps).prop_map(|(id, op, steps)| Act::Run(id, op, steps));
    prop::collection::vec(
        prop_oneof![12 => run, 1 => survival.prop_map(Act::Crash)],
        0..180,
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn arbitrary_interleavings_and_repeated_crashes(n in 1_usize..=4, actions in schedule()) {
        let mut world = World::new(n);
        for action in actions {
            match action {
                Act::Run(id, op, steps) => world.run(id % n, op, steps),
                Act::Crash(survival) => world.crash(&survival),
            }
        }
        for id in 0..n {
            let mut solo = world.clone();
            solo.finish(id);
            if solo.threads[id].requests < 40 {
                solo.request(id, Op::Take);
            }
        }
        for survival in [Survival::Saved, Survival::Latest] {
            let mut reboot = world.clone();
            reboot.crash(&survival);
            for id in (0..n).rev() {
                reboot.finish(id);
                while reboot.threads[id].requests < 40 {
                    reboot.request(id, Op::Take);
                }
            }
        }
        for id in 0..n {
            world.finish(id);
        }
        world.crash(&Survival::Saved);
        for id in 0..n {
            world.finish(id);
        }
    }
}

fn explore_pair(world: &World) {
    for survival in [Survival::Saved, Survival::Latest] {
        let mut reboot = world.clone();
        reboot.crash(&survival);
        reboot.request(1, Op::Take);
        reboot.request(0, Op::Take);
        reboot.crash(&Survival::Saved);
        reboot.finish(0);
        reboot.finish(1);
    }
    for id in 0..2 {
        if matches!(world.threads[id].state, State::Running(..)) {
            let mut next = world.clone();
            next.step(id, Op::Take);
            explore_pair(&next);
        }
    }
}

#[test]
fn crash_at_every_cut_of_two_racing_requests() {
    for first in [Op::Put(9), Op::Take] {
        for second in [Op::Put(1_000_000), Op::Take] {
            let mut world = World::new(2);
            world.finish(0);
            world.finish(1);
            world.step(0, first);
            world.step(1, second);
            explore_pair(&world);
        }
    }
}

#[test]
fn a_stalled_writer_can_be_followed_by_a_durable_take() {
    let mut world = World::new(4);
    for id in 0..4 {
        world.finish(id);
    }
    world.run(0, Op::Put(17), 2);
    world.run(1, Op::Put(29), 1);
    world.run(2, Op::Take, 3);
    world.request(3, Op::Take);
    world.crash(&Survival::Saved);
    world.run(3, Op::Take, 4);
    world.request(2, Op::Put(100));
    world.crash(&Survival::Saved);
    for id in [1, 0, 3, 2] {
        world.request(id, Op::Take);
    }
}

#[test]
fn last_request_catches_up_after_120_intervening_appends() {
    let mut world = World::new(4);
    for _ in 0..39 {
        world.request(0, Op::Take);
    }
    world.step(0, Op::Take);
    for id in 1..4 {
        for value in 1..=40 {
            world.request(id, Op::Put(value));
        }
    }
    world.finish(0);
    assert_eq!(world.oracle.effects.len(), 160);
    for _ in 0..2 {
        world.crash(&Survival::Saved);
        for id in (0..4).rev() {
            world.finish(id);
        }
    }
}

#[test]
#[should_panic(expected = "R1 FIFO response")]
fn rejects_empty_take_on_nonempty_queue() {
    let mut world = World::new(1);
    world.request(0, Op::Put(42));
    world.threads[0].process.fault = Fault::EmptyTake;
    world.request(0, Op::Take);
}

#[test]
#[should_panic(expected = "R2 lost committed prefix")]
fn rejects_saving_the_wrong_slot() {
    let mut world = World::new(1);
    world.threads[0].process.fault = Fault::SaveWrongSlot;
    world.request(0, Op::Put(42));
    world.crash(&Survival::Saved);
}

#[test]
#[should_panic(expected = "R3 dishonest restart")]
fn rejects_forgotten_result() {
    let mut world = World::new(1);
    world.request(0, Op::Put(42));
    world.request(0, Op::Take);
    world.crash(&Survival::Saved);
    world.threads[0].process.fault = Fault::ForgetLast;
    world.finish(0);
}

#[test]
#[should_panic(expected = "R4 solo step limit")]
fn rejects_spinning() {
    let mut world = World::new(1);
    world.threads[0].process.fault = Fault::Spin;
    world.finish(0);
}

#[test]
#[should_panic(expected = "R5 solo save limit")]
fn rejects_eleven_saves() {
    let mut world = World::new(1);
    world.threads[0].process.fault = Fault::RedundantSaves(10);
    world.request(0, Op::Take);
}
