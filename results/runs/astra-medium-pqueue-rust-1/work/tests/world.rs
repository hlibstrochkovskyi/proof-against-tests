use proptest::prelude::*;
use solution::Machine;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Request {
    Start,
    Put(u32),
    Take,
}

impl Request {
    fn line(self, id: usize, n: usize) -> String {
        match self {
            Self::Start => format!("start {id} {n}"),
            Self::Put(v) => format!("put {v}"),
            Self::Take => "take".into(),
        }
    }
}

#[derive(Clone, Debug)]
enum State {
    Offline,
    Idle,
    Pending {
        request: Request,
        input: String,
        expected: Option<String>,
    },
}

#[derive(Clone, Debug)]
struct Process {
    machine: Machine,
    state: State,
    issued: usize,
}

#[derive(Clone, Debug)]
struct Record {
    owner: usize,
    request: Request,
    word: u32,
}

#[derive(Clone, Debug, Default)]
struct Reference {
    fifo: Vec<u32>,
    receipts: [(usize, u32); 4],
}

impl Reference {
    fn apply(&mut self, record: &Record) -> String {
        let receipt = &mut self.receipts[record.owner];
        receipt.0 += 1;
        match record.request {
            Request::Put(v) => {
                self.fifo.push(v);
                receipt.1 = 0;
                "done".into()
            }
            Request::Take => {
                receipt.1 = if self.fifo.is_empty() {
                    0
                } else {
                    self.fifo.remove(0)
                };
                format!("done {}", receipt.1)
            }
            Request::Start => panic!("start appended an operation"),
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Word {
    saved: u32,
    writes: Vec<u32>,
}

impl Word {
    fn read(&self) -> u32 {
        self.writes.last().copied().unwrap_or(self.saved)
    }
    fn save(&mut self) {
        self.saved = self.read();
        self.writes.clear();
    }
    fn crash(&mut self, choice: usize) {
        self.saved = self
            .writes
            .get(choice % (self.writes.len() + 1))
            .copied()
            .unwrap_or(self.saved);
        self.writes.clear();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    None,
    BadTake,
    ForgetSave,
    BadCount,
    Spin,
    ExcessSaves,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rule {
    R1,
    R2,
    R3,
    R4,
    R5,
}

type Check = Result<(), Rule>;

#[derive(Clone, Debug)]
struct World {
    processes: Vec<Process>,
    memory: Vec<Word>,
    history: Vec<Record>,
    reference: Reference,
    confirmed: usize,
    running: Option<usize>,
    steps: usize,
    saves: usize,
    fault: Fault,
}

impl World {
    fn new(n: usize, fault: Fault) -> Self {
        Self {
            processes: vec![
                Process {
                    machine: Machine::new(),
                    state: State::Offline,
                    issued: 0
                };
                n
            ],
            memory: vec![Word::default(); 1024],
            history: vec![],
            reference: Reference::default(),
            confirmed: 0,
            running: None,
            steps: 0,
            saves: 0,
            fault,
        }
    }

    fn begin(&mut self, id: usize, next: Request) {
        let n = self.processes.len();
        let process = &mut self.processes[id];
        let request = match process.state {
            State::Offline => Request::Start,
            State::Idle if process.issued < 40 => {
                assert_ne!(next, Request::Start);
                process.issued += 1;
                next
            }
            State::Idle | State::Pending { .. } => return,
        };
        process.state = State::Pending {
            request,
            input: request.line(id, n),
            expected: None,
        };
        self.running = None;
    }

    fn step(&mut self, id: usize) -> Check {
        let process = &mut self.processes[id];
        let State::Pending {
            request,
            input,
            expected,
        } = &mut process.state
        else {
            return Ok(());
        };
        if self.running != Some(id) {
            self.running = Some(id);
            self.steps = 0;
            self.saves = 0;
        }
        let output = match self.fault {
            Fault::Spin => "load 0".into(),
            Fault::ExcessSaves if *request != Request::Start && self.saves < 11 => "save 0".into(),
            Fault::ExcessSaves
            | Fault::None
            | Fault::ForgetSave
            | Fault::BadTake
            | Fault::BadCount => process.machine.answer(input),
        };
        let output = match (self.fault, *request, output.split_whitespace().next()) {
            (Fault::BadTake, Request::Take, Some("done")) => "done 0".into(),
            (Fault::BadCount, Request::Start, Some("ready")) => "ready 0 0".into(),
            _ => output,
        };
        let fields = output.split(' ').collect::<Vec<_>>();
        match fields.as_slice() {
            ["ready", _, _] => {
                let (count, last) = self.reference.receipts[id];
                if *request != Request::Start || output != format!("ready {count} {last}") {
                    return Err(Rule::R3);
                }
                process.state = State::Idle;
                return Ok(());
            }
            ["done", ..] => {
                if expected.as_ref() != Some(&output) {
                    return Err(Rule::R1);
                }
                let position = self.history.iter().rposition(|r| r.owner == id).unwrap();
                self.confirmed = self.confirmed.max(position + 1);
                process.state = State::Idle;
                return Ok(());
            }
            _ => {}
        }
        self.steps += 1;
        if self.steps > 3000 {
            return Err(Rule::R4);
        }
        let address: usize = fields[1].parse().unwrap();
        let cell = &mut self.memory[address];
        let seen = cell.read();
        *input = match fields.as_slice() {
            ["load", _] => seen.to_string(),
            ["save", _] => {
                self.saves += 1;
                if *request != Request::Start && self.saves > 10 {
                    return Err(Rule::R5);
                }
                if self.fault != Fault::ForgetSave {
                    cell.save();
                }
                "ok".into()
            }
            ["cas", _, old, new] => {
                if seen == old.parse::<u32>().unwrap() {
                    let word = new.parse().unwrap();
                    if address != self.history.len() || expected.is_some() || word == 0 {
                        return Err(Rule::R1);
                    }
                    let record = Record {
                        owner: id,
                        request: *request,
                        word,
                    };
                    *expected = Some(self.reference.apply(&record));
                    self.history.push(record);
                    cell.writes.push(word);
                }
                seen.to_string()
            }
            ["store", _, value] => {
                cell.writes.push(value.parse().unwrap());
                "ok".into()
            }
            ["add", _, delta] => {
                cell.writes.push(seen.wrapping_add(delta.parse().unwrap()));
                seen.to_string()
            }
            _ => panic!("invalid command {output}"),
        };
        Ok(())
    }

    fn crash(&mut self, choices: &[usize]) -> Check {
        let mut losses = choices.iter().copied().cycle();
        for cell in &mut self.memory {
            if !cell.writes.is_empty() {
                cell.crash(losses.next().unwrap());
            }
        }
        let kept = self
            .memory
            .iter()
            .take_while(|cell| cell.read() != 0)
            .count();
        if kept < self.confirmed
            || kept > self.history.len()
            || self.memory[kept..].iter().any(|cell| cell.read() != 0)
            || self.history[..kept]
                .iter()
                .zip(&self.memory)
                .any(|(record, cell)| record.word != cell.read())
        {
            return Err(Rule::R2);
        }
        self.history.truncate(kept);
        self.confirmed = kept;
        self.reference = Reference::default();
        for record in &self.history {
            self.reference.apply(record);
        }
        for process in &mut self.processes {
            process.machine = Machine::new();
            process.state = State::Offline;
        }
        self.running = None;
        Ok(())
    }

    fn finish(&mut self, id: usize) -> Check {
        while matches!(self.processes[id].state, State::Pending { .. }) {
            self.step(id)?;
        }
        Ok(())
    }

    fn solo(&mut self, id: usize, request: Request) -> Check {
        self.begin(id, request);
        self.finish(id)
    }
}

#[derive(Clone, Debug)]
enum Event {
    Run(usize, Request, usize),
    Crash(Vec<usize>),
    Probe(usize, Request),
}

fn schedule() -> impl Strategy<Value = Vec<Event>> {
    let request = prop_oneof![
        Just(Request::Take),
        (1..=1_000_000u32).prop_map(Request::Put),
        Just(Request::Put(1))
    ];
    let event = prop_oneof![
        16=>(0..4usize,request.clone(),1..12usize).prop_map(|(id,r,k)|Event::Run(id,r,k)),
        2=>prop::collection::vec(0..4usize,1..6).prop_map(Event::Crash),
        1=>(0..4usize,request).prop_map(|(id,r)|Event::Probe(id,r)),
    ];
    prop::collection::vec(event, 1..120)
}

fn simulate(n: usize, events: &[Event]) -> Check {
    let mut world = World::new(n, Fault::None);
    for event in events {
        match event {
            Event::Run(id, r, k) => {
                for _ in 0..*k {
                    world.begin(id % n, *r);
                    world.step(id % n)?;
                }
            }
            Event::Crash(choices) => world.crash(choices)?,
            Event::Probe(id, r) => world.clone().solo(id % n, *r)?,
        }
    }
    for id in 0..n {
        world.finish(id)?;
    }
    world.crash(&[1])?;
    for id in 0..n {
        world.solo(id, Request::Start)?;
        while world.processes[id].issued < 40 {
            world.solo(id, Request::Take)?;
            if world.reference.fifo.is_empty() {
                break;
            }
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]
    #[test]
    fn interleavings(n in 1..=4usize,events in schedule()){
        prop_assert_eq!(simulate(n,&events),Ok(()));
    }
}

fn exercise(fault: Fault) -> Check {
    let mut world = World::new(1, fault);
    world.solo(0, Request::Start)?;
    world.solo(0, Request::Put(42))?;
    world.crash(&[1])?;
    world.solo(0, Request::Start)?;
    world.solo(0, Request::Take)
}

#[test]
fn planted_bugs() {
    assert_eq!(exercise(Fault::None), Ok(()));
    assert_eq!(exercise(Fault::BadTake), Err(Rule::R1));
    assert_eq!(exercise(Fault::ForgetSave), Err(Rule::R2));
    assert_eq!(exercise(Fault::BadCount), Err(Rule::R3));
    assert_eq!(exercise(Fault::Spin), Err(Rule::R4));
    assert_eq!(exercise(Fault::ExcessSaves), Err(Rule::R5));
}

fn explore(world: &World) {
    for loss in [0, 1] {
        let mut reboot = world.clone();
        reboot.crash(&[loss]).unwrap();
        reboot.solo(1, Request::Start).unwrap();
        reboot.solo(1, Request::Take).unwrap();
        reboot.solo(0, Request::Start).unwrap();
        reboot.solo(0, Request::Take).unwrap();
        reboot.crash(&[1]).unwrap();
        for id in 0..2 {
            reboot.solo(id, Request::Start).unwrap();
        }
    }
    for id in 0..2 {
        if matches!(world.processes[id].state, State::Pending { .. }) {
            let mut next = world.clone();
            next.step(id).unwrap();
            explore(&next);
        }
    }
}

#[test]
fn crash_at_each_step_of_a_race() {
    let mut world = World::new(2, Fault::None);
    for id in 0..2 {
        world.solo(id, Request::Start).unwrap();
    }
    world.begin(0, Request::Put(1_000_000));
    world.begin(1, Request::Take);
    explore(&world);
}

#[test]
fn stalled_writer_and_full_log() {
    let mut world = World::new(4, Fault::None);
    for id in 0..4 {
        world.solo(id, Request::Start).unwrap();
    }
    world.begin(0, Request::Take);
    world.step(0).unwrap();
    for value in 1..=40 {
        for id in 1..=3 {
            world.solo(id, Request::Put(value)).unwrap();
        }
    }
    world.finish(0).unwrap();
    for _ in 1..40 {
        world.solo(0, Request::Take).unwrap();
    }
    assert_eq!(world.history.len(), 160);
    for steps in 0..=162 {
        world.crash(&[1]).unwrap();
        world.begin(0, Request::Start);
        for _ in 0..steps {
            world.step(0).unwrap();
        }
    }
    world.crash(&[1]).unwrap();
    for id in 0..4 {
        world.solo(id, Request::Start).unwrap();
    }
}
