use proptest::prelude::*;
use solution::Machine;
use std::collections::VecDeque;

const WORDS: usize = 8;
const SOLO_LIMIT: u32 = 40;
const DRAIN_LIMIT: usize = 20_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rule {
    R1,
    R2,
    R3,
    R4,
    R5,
    R6,
    Protocol,
}

#[derive(Debug)]
struct Violation {
    rule: Rule,
    detail: String,
}

type Outcome<T> = Result<T, Violation>;

fn fail<T>(rule: Rule, detail: impl Into<String>) -> Outcome<T> {
    Err(Violation {
        rule,
        detail: detail.into(),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Req {
    Lock(Mode),
    Unlock(Mode),
}

impl Req {
    fn line(self) -> &'static str {
        match self {
            Self::Lock(Mode::Read) => "lock_read",
            Self::Lock(Mode::Write) => "lock_write",
            Self::Unlock(Mode::Read) => "unlock_read",
            Self::Unlock(Mode::Write) => "unlock_write",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mem {
    Load(usize),
    Store(usize, u32),
    Cas(usize, u32, u32),
    Add(usize, u32),
    Wait(usize, u32),
    Wake(usize, u32),
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Finish {
    Done,
    Asleep,
    Stuck,
}

fn number(text: &str) -> Outcome<u32> {
    text.parse()
        .or_else(|_| fail(Rule::Protocol, format!("not a number: {text}")))
}

fn word(text: &str) -> Outcome<usize> {
    let index = usize::try_from(number(text)?).unwrap_or(usize::MAX);
    if index < WORDS {
        Ok(index)
    } else {
        fail(Rule::Protocol, format!("no such word: {text}"))
    }
}

fn parse(line: &str) -> Outcome<Mem> {
    let parts: Vec<&str> = line.split(' ').collect();
    match parts.as_slice() {
        ["load", w] => Ok(Mem::Load(word(w)?)),
        ["store", w, v] => Ok(Mem::Store(word(w)?, number(v)?)),
        ["cas", w, o, n] => Ok(Mem::Cas(word(w)?, number(o)?, number(n)?)),
        ["add", w, d] => Ok(Mem::Add(word(w)?, number(d)?)),
        ["wait", w, v] => Ok(Mem::Wait(word(w)?, number(v)?)),
        ["wake", w, n] => Ok(Mem::Wake(word(w)?, number(n)?)),
        ["done"] => Ok(Mem::Done),
        _ => fail(Rule::Protocol, format!("bad output: {line}")),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Status {
    Idle,
    Ready(Mem),
    Asleep(usize, u32),
}

#[derive(Clone, Debug)]
struct Thread {
    machine: Machine,
    plan: VecDeque<Req>,
    status: Status,
    current: Option<Req>,
    holding: Option<Mode>,
    must_wait: bool,
    contended: bool,
}

#[derive(Clone, Copy, Debug)]
enum Action {
    Run { thread: usize, pick: usize },
    Spurious { thread: usize },
}

#[derive(Clone, Debug)]
struct World {
    memory: [u32; WORDS],
    threads: Vec<Thread>,
    pick: usize,
}

fn plan(items: &[(Mode, bool)]) -> VecDeque<Req> {
    let mut out = VecDeque::new();
    for &(mode, release) in items {
        out.push_back(Req::Lock(mode));
        if release {
            out.push_back(Req::Unlock(mode));
        } else {
            break;
        }
    }
    out
}

impl World {
    fn new(plans: &[Vec<(Mode, bool)>]) -> Self {
        let threads = plans
            .iter()
            .map(|items| Thread {
                machine: Machine::new(),
                plan: plan(items),
                status: Status::Idle,
                current: None,
                holding: None,
                must_wait: false,
                contended: false,
            })
            .collect();
        Self {
            memory: [0; WORDS],
            threads,
            pick: 0,
        }
    }

    fn run(&mut self, actions: &[Action]) -> Outcome<()> {
        let count = self.threads.len();
        for action in actions {
            match *action {
                Action::Run { thread, pick } => {
                    self.pick = pick;
                    self.step(thread % count)?;
                }
                Action::Spurious { thread } => {
                    let t = thread % count;
                    if let Status::Asleep(..) = self.threads[t].status {
                        self.feed(t, "woke")?;
                    }
                }
            }
        }
        self.pick = 0;
        let mut budget = DRAIN_LIMIT;
        while let Some(t) = (0..count).find(|&t| self.runnable(t)) {
            if budget == 0 {
                return fail(Rule::Protocol, "did not settle");
            }
            budget -= 1;
            self.step(t)?;
        }
        let holder = self.threads.iter().any(|th| th.holding.is_some());
        let asleep = self
            .threads
            .iter()
            .any(|th| matches!(th.status, Status::Asleep(..)));
        if asleep && !holder {
            return fail(
                Rule::R2,
                "threads asleep, nobody holds the lock, all others finished",
            );
        }
        Ok(())
    }

    fn runnable(&self, t: usize) -> bool {
        match self.threads[t].status {
            Status::Ready(_) => true,
            Status::Idle => !self.threads[t].plan.is_empty(),
            Status::Asleep(..) => false,
        }
    }

    fn step(&mut self, t: usize) -> Outcome<()> {
        let result = match self.threads[t].status {
            Status::Idle => {
                if self.threads[t].plan.is_empty() {
                    Ok(())
                } else {
                    self.start(t)
                }
            }
            Status::Ready(_) => self.execute(t),
            Status::Asleep(..) => Ok(()),
        };
        self.mark();
        result
    }

    fn mark(&mut self) {
        let busy: Vec<usize> = (0..self.threads.len())
            .filter(|&u| self.threads[u].current.is_some() || self.threads[u].holding.is_some())
            .collect();
        if busy.len() > 1 {
            for u in busy {
                self.threads[u].contended = true;
            }
        }
    }

    fn start(&mut self, t: usize) -> Outcome<()> {
        let Some(req) = self.threads[t].plan.pop_front() else {
            return fail(Rule::Protocol, "no request left");
        };
        let writer_asleep = self.threads.iter().any(|th| {
            matches!(th.status, Status::Asleep(..)) && th.current == Some(Req::Lock(Mode::Write))
        });
        let writer_active = self.threads.iter().any(|th| {
            th.current == Some(Req::Lock(Mode::Write)) || th.holding == Some(Mode::Write)
        });
        let th = &mut self.threads[t];
        th.current = Some(req);
        th.must_wait = req == Req::Lock(Mode::Read) && writer_asleep;
        th.contended = false;
        if let Req::Unlock(_) = req {
            th.holding = None;
        }
        self.feed(t, req.line())?;
        if let Req::Unlock(_) = req {
            self.execute(t)?;
        }
        self.mark();
        let mut alone = self.clone();
        let (steps, finish) = alone.run_alone(t)?;
        if steps > SOLO_LIMIT || finish == Finish::Stuck {
            return fail(
                Rule::R5,
                format!("thread {t} took {steps} steps alone on {req:?}"),
            );
        }
        if req == Req::Lock(Mode::Read) && !writer_active && finish == Finish::Asleep {
            return fail(
                Rule::R3,
                format!("thread {t} slept on a read with no writer around"),
            );
        }
        Ok(())
    }

    fn run_alone(&mut self, t: usize) -> Outcome<(u32, Finish)> {
        let mut steps = 0;
        loop {
            match self.threads[t].status {
                Status::Idle => return Ok((steps, Finish::Done)),
                Status::Asleep(..) => return Ok((steps, Finish::Asleep)),
                Status::Ready(_) => {}
            }
            if steps > SOLO_LIMIT {
                return Ok((steps, Finish::Stuck));
            }
            steps += 1;
            self.execute(t)?;
        }
    }

    fn feed(&mut self, t: usize, line: &str) -> Outcome<()> {
        let out = self.threads[t].machine.answer(line);
        let mem = parse(&out)?;
        if mem == Mem::Done {
            self.complete(t)
        } else {
            self.threads[t].status = Status::Ready(mem);
            Ok(())
        }
    }

    fn complete(&mut self, t: usize) -> Outcome<()> {
        let Some(req) = self.threads[t].current.take() else {
            return fail(Rule::Protocol, "done outside a request");
        };
        self.threads[t].status = Status::Idle;
        match req {
            Req::Lock(Mode::Read) => {
                if self.threads[t].must_wait {
                    return fail(Rule::R4, format!("reader {t} got in before any writer"));
                }
                if self.others_hold(t, Mode::Write) {
                    return fail(Rule::R1, format!("reader {t} entered beside a writer"));
                }
                self.threads[t].holding = Some(Mode::Read);
            }
            Req::Lock(Mode::Write) => {
                if self.others_hold(t, Mode::Read) || self.others_hold(t, Mode::Write) {
                    return fail(Rule::R1, format!("writer {t} entered while others hold"));
                }
                self.threads[t].holding = Some(Mode::Write);
                for th in &mut self.threads {
                    th.must_wait = false;
                }
            }
            Req::Unlock(_) => {}
        }
        Ok(())
    }

    fn others_hold(&self, t: usize, mode: Mode) -> bool {
        self.threads
            .iter()
            .enumerate()
            .any(|(u, th)| u != t && th.holding == Some(mode))
    }

    fn guard_r6(&self, t: usize, what: &str) -> Outcome<()> {
        if self.threads[t].contended {
            Ok(())
        } else {
            fail(
                Rule::R6,
                format!("thread {t} used {what} while nobody else was busy"),
            )
        }
    }

    fn execute(&mut self, t: usize) -> Outcome<()> {
        let mem = match self.threads[t].status {
            Status::Ready(mem) => mem,
            Status::Idle | Status::Asleep(..) => return fail(Rule::Protocol, "nothing to execute"),
        };
        match mem {
            Mem::Load(w) => {
                let value = self.memory[w];
                self.feed(t, &value.to_string())
            }
            Mem::Store(w, value) => {
                self.memory[w] = value;
                self.feed(t, "ok")
            }
            Mem::Cas(w, old, new) => {
                let seen = self.memory[w];
                if seen == old {
                    self.memory[w] = new;
                }
                self.feed(t, &seen.to_string())
            }
            Mem::Add(w, delta) => {
                let seen = self.memory[w];
                self.memory[w] = seen.wrapping_add(delta);
                self.feed(t, &seen.to_string())
            }
            Mem::Wait(w, value) => {
                self.guard_r6(t, "wait")?;
                if self.memory[w] == value {
                    self.threads[t].status = Status::Asleep(w, value);
                    Ok(())
                } else {
                    self.feed(t, "stale")
                }
            }
            Mem::Wake(w, n) => {
                self.guard_r6(t, "wake")?;
                let sleepers: Vec<usize> = (0..self.threads.len())
                    .filter(|&u| matches!(self.threads[u].status, Status::Asleep(x, _) if x == w))
                    .collect();
                let count = usize::try_from(n).unwrap_or(usize::MAX).min(sleepers.len());
                let start = if sleepers.is_empty() {
                    0
                } else {
                    self.pick % sleepers.len()
                };
                for k in 0..count {
                    let u = sleepers.get((start + k) % sleepers.len()).copied();
                    if let Some(u) = u {
                        self.feed(u, "woke")?;
                    }
                }
                let woken = u32::try_from(count).unwrap_or(u32::MAX);
                self.feed(t, &woken.to_string())
            }
            Mem::Done => fail(Rule::Protocol, "done was executed"),
        }
    }
}

fn scenario() -> impl Strategy<Value = (Vec<Vec<(Mode, bool)>>, Vec<Action>)> {
    let mode = prop_oneof![Just(Mode::Read), Just(Mode::Write)];
    let items = prop::collection::vec((mode, any::<bool>()), 0..4);
    let plans = prop::collection::vec(items, 1..=8);
    let action = prop_oneof![
        (0usize..8, 0usize..8).prop_map(|(thread, pick)| Action::Run { thread, pick }),
        (0usize..8).prop_map(|thread| Action::Spurious { thread }),
    ];
    (plans, prop::collection::vec(action, 0..300))
}

fn check_rule(
    rule: Rule,
    plans: &[Vec<(Mode, bool)>],
    actions: &[Action],
) -> Result<(), TestCaseError> {
    let mut world = World::new(plans);
    match world.run(actions) {
        Err(v) if v.rule == rule || v.rule == Rule::Protocol => {
            Err(TestCaseError::fail(format!("{:?}: {}", v.rule, v.detail)))
        }
        _ => Ok(()),
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn r1_exclusion((plans, actions) in scenario()) {
        check_rule(Rule::R1, &plans, &actions)?;
    }

    #[test]
    fn r2_nobody_sleeps_forever((plans, actions) in scenario()) {
        check_rule(Rule::R2, &plans, &actions)?;
    }

    #[test]
    fn r3_readers_share((plans, actions) in scenario()) {
        check_rule(Rule::R3, &plans, &actions)?;
    }

    #[test]
    fn r4_writers_go_first((plans, actions) in scenario()) {
        check_rule(Rule::R4, &plans, &actions)?;
    }

    #[test]
    fn r5_no_busy_waiting((plans, actions) in scenario()) {
        check_rule(Rule::R5, &plans, &actions)?;
    }

    #[test]
    fn r6_quiet_when_free((plans, actions) in scenario()) {
        check_rule(Rule::R6, &plans, &actions)?;
    }
}
