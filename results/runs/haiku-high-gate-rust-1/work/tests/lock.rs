use proptest::prelude::*;
use solution::Machine;

const THREADS: usize = 6;
const WORDS: usize = 8;
const SOLO_STEPS: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Read,
    Write,
}

fn conflict(a: Kind, b: Kind) -> bool {
    a == Kind::Write || b == Kind::Write
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Lock(Kind),
    Unlock(Kind),
}

impl Mode {
    fn kind(self) -> Kind {
        match self {
            Self::Lock(kind) | Self::Unlock(kind) => kind,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Request {
    id: u64,
    mode: Mode,
    ahead: Vec<(usize, u64)>,
    cancelled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Activity {
    Idle,
    Holding(Kind),
    Requesting(Request),
    Sleeping(Request, usize, u32),
}

#[derive(Clone, Debug)]
struct Thread {
    machine: Machine,
    activity: Activity,
    line: Option<String>,
}

#[derive(Clone, Debug)]
struct World {
    mem: [u32; WORDS],
    threads: Vec<Thread>,
    requests: u64,
}

#[derive(Clone, Copy, Debug)]
enum Action {
    Step(usize),
    Begin(usize, Kind),
    Spurious(usize),
    Cancel(usize),
}

fn word(text: &str) -> Result<usize, String> {
    text.parse::<usize>()
        .ok()
        .filter(|w| *w < WORDS)
        .ok_or_else(|| format!("bad word {text}"))
}

fn number(text: &str) -> Result<u32, String> {
    text.parse::<u32>()
        .map_err(|_| format!("bad number {text}"))
}

impl World {
    fn new() -> Self {
        let threads = (1..=THREADS)
            .map(|i| {
                let mut machine = Machine::new();
                assert_eq!(machine.answer(&format!("thread {i}")), "done");
                Thread {
                    machine,
                    activity: Activity::Idle,
                    line: None,
                }
            })
            .collect();
        Self {
            mem: [0; WORDS],
            threads,
            requests: 0,
        }
    }

    fn apply(&mut self, action: Action) -> Result<(), String> {
        match action {
            Action::Step(t) => self.step(t)?,
            Action::Begin(t, want) => self.begin(t, want)?,
            Action::Spurious(t) => self.interrupt(t, "woke"),
            Action::Cancel(t) => self.interrupt(t, "cancel"),
        }
        self.check_exclusion()?;
        self.check_sleepers()?;
        self.check_solo()
    }

    fn step(&mut self, t: usize) -> Result<(), String> {
        let Some(line) = self.threads[t].line.take() else {
            return Ok(());
        };
        let out = self.threads[t].machine.answer(&line);
        self.exec(t, &out)
    }

    fn begin(&mut self, t: usize, want: Kind) -> Result<(), String> {
        let mode = match self.threads[t].activity {
            Activity::Idle => Mode::Lock(want),
            Activity::Holding(kind) => Mode::Unlock(kind),
            Activity::Requesting(_) | Activity::Sleeping(..) => return Ok(()),
        };
        let line = match mode {
            Mode::Lock(Kind::Read) => "lock_read",
            Mode::Lock(Kind::Write) => "lock_write",
            Mode::Unlock(_) => "unlock",
        };
        let ahead = match mode {
            Mode::Lock(kind) => self.sleeping_conflicts(t, kind),
            Mode::Unlock(_) => Vec::new(),
        };
        self.requests += 1;
        let request = Request {
            id: self.requests,
            mode,
            ahead,
            cancelled: false,
        };
        self.threads[t].activity = Activity::Requesting(request);
        let out = self.threads[t].machine.answer(line);
        self.exec(t, &out)
    }

    fn sleeping_conflicts(&self, t: usize, kind: Kind) -> Vec<(usize, u64)> {
        self.threads
            .iter()
            .enumerate()
            .filter_map(|(u, thread)| match &thread.activity {
                Activity::Sleeping(request, _, _) if u != t => match request.mode {
                    Mode::Lock(other) if conflict(other, kind) => Some((u, request.id)),
                    Mode::Lock(_) | Mode::Unlock(_) => None,
                },
                Activity::Idle
                | Activity::Holding(_)
                | Activity::Requesting(_)
                | Activity::Sleeping(..) => None,
            })
            .collect()
    }

    fn interrupt(&mut self, t: usize, reply: &str) {
        let thread = &mut self.threads[t];
        if !matches!(thread.activity, Activity::Sleeping(..)) {
            return;
        }
        let Activity::Sleeping(mut request, _, _) =
            std::mem::replace(&mut thread.activity, Activity::Idle)
        else {
            return;
        };
        request.cancelled |= reply == "cancel";
        thread.activity = Activity::Requesting(request);
        thread.line = Some(reply.to_owned());
    }

    fn others_busy(&self, t: usize) -> bool {
        self.threads
            .iter()
            .enumerate()
            .any(|(u, thread)| u != t && !matches!(thread.activity, Activity::Idle))
    }

    fn writer_inside(&self, t: usize) -> bool {
        self.threads.iter().enumerate().any(|(u, thread)| {
            u != t
                && match &thread.activity {
                    Activity::Holding(kind) => *kind == Kind::Write,
                    Activity::Requesting(request) | Activity::Sleeping(request, _, _) => {
                        request.mode.kind() == Kind::Write
                    }
                    Activity::Idle => false,
                }
        })
    }

    fn exec(&mut self, t: usize, out: &str) -> Result<(), String> {
        let parts: Vec<&str> = out.split(' ').collect();
        let reply = match parts.as_slice() {
            ["load", w] => {
                let w = word(w)?;
                Some(self.mem[w].to_string())
            }
            ["cas", w, old, new] => {
                let w = word(w)?;
                let (old, new) = (number(old)?, number(new)?);
                let seen = self.mem[w];
                if seen == old {
                    self.mem[w] = new;
                }
                Some(seen.to_string())
            }
            ["add", w, delta] => {
                let w = word(w)?;
                let delta = number(delta)?;
                let seen = self.mem[w];
                self.mem[w] = seen.wrapping_add(delta);
                Some(seen.to_string())
            }
            ["wait", w, value] => return self.sleep(t, word(w)?, number(value)?),
            ["wake", w, limit] => {
                let (w, limit) = (word(w)?, number(limit)?);
                Some(self.wake(t, w, limit)?.to_string())
            }
            ["done"] => return self.finish(t, true),
            ["gave_up"] => return self.finish(t, false),
            _ => return Err(format!("thread {t} printed {out}")),
        };
        self.threads[t].line = reply;
        Ok(())
    }

    fn sleep(&mut self, t: usize, w: usize, value: u32) -> Result<(), String> {
        if !self.others_busy(t) {
            return Err(format!("R6: thread {t} waited while all others were idle"));
        }
        let Activity::Requesting(request) =
            std::mem::replace(&mut self.threads[t].activity, Activity::Idle)
        else {
            return Err(format!("thread {t} waited outside a request"));
        };
        if request.cancelled {
            return Err(format!("thread {t} waited after cancel"));
        }
        if self.mem[w] != value {
            self.threads[t].activity = Activity::Requesting(request);
            self.threads[t].line = Some("stale".to_owned());
            return Ok(());
        }
        if request.mode.kind() == Kind::Read && !self.writer_inside(t) {
            return Err(format!(
                "R4: reader {t} slept while no writer held or waited"
            ));
        }
        self.threads[t].activity = Activity::Sleeping(request, w, value);
        Ok(())
    }

    fn wake(&mut self, t: usize, w: usize, limit: u32) -> Result<u32, String> {
        if !self.others_busy(t) {
            return Err(format!("R6: thread {t} woke while all others were idle"));
        }
        let mut woken = 0;
        for thread in &mut self.threads {
            if woken == limit {
                break;
            }
            if !matches!(thread.activity, Activity::Sleeping(_, on, _) if on == w) {
                continue;
            }
            let Activity::Sleeping(request, _, _) =
                std::mem::replace(&mut thread.activity, Activity::Idle)
            else {
                continue;
            };
            thread.activity = Activity::Requesting(request);
            thread.line = Some("woke".to_owned());
            woken += 1;
        }
        Ok(woken)
    }

    fn finish(&mut self, t: usize, done: bool) -> Result<(), String> {
        let Activity::Requesting(request) =
            std::mem::replace(&mut self.threads[t].activity, Activity::Idle)
        else {
            return Err(format!("thread {t} ended a request it was not in"));
        };
        self.threads[t].line = None;
        match (request.mode, done) {
            (Mode::Lock(kind), true) => {
                for (u, id) in &request.ahead {
                    if self.still_waiting(*u, *id) {
                        return Err(format!("R3: thread {t} got the lock before thread {u}"));
                    }
                }
                self.threads[t].activity = Activity::Holding(kind);
                Ok(())
            }
            (Mode::Unlock(_), true) => Ok(()),
            (Mode::Lock(_), false) if request.cancelled => Ok(()),
            (Mode::Lock(_) | Mode::Unlock(_), false) => {
                Err(format!("thread {t} gave up without a cancel"))
            }
        }
    }

    fn still_waiting(&self, u: usize, id: u64) -> bool {
        match &self.threads[u].activity {
            Activity::Requesting(request) | Activity::Sleeping(request, _, _) => {
                request.id == id && !request.cancelled
            }
            Activity::Idle | Activity::Holding(_) => false,
        }
    }

    fn holders(&self, kind: Kind) -> usize {
        self.threads
            .iter()
            .filter(|thread| thread.activity == Activity::Holding(kind))
            .count()
    }

    fn check_exclusion(&self) -> Result<(), String> {
        let writers = self.holders(Kind::Write);
        let readers = self.holders(Kind::Read);
        if writers > 1 || (writers == 1 && readers > 0) {
            return Err(format!(
                "R1: {writers} writers and {readers} readers hold the lock"
            ));
        }
        Ok(())
    }

    fn check_sleepers(&self) -> Result<(), String> {
        let all_resting = self.threads.iter().all(|thread| {
            matches!(
                thread.activity,
                Activity::Idle | Activity::Holding(_) | Activity::Sleeping(..)
            )
        });
        if !all_resting {
            return Ok(());
        }
        let justified = self.threads.iter().any(|thread| match &thread.activity {
            Activity::Sleeping(request, _, _) => self.threads.iter().any(|holder| {
                matches!(holder.activity, Activity::Holding(kind) if conflict(request.mode.kind(), kind))
            }),
            Activity::Idle | Activity::Holding(_) | Activity::Requesting(_) => false,
        });
        let anyone_asleep = self
            .threads
            .iter()
            .any(|thread| matches!(thread.activity, Activity::Sleeping(..)));
        if anyone_asleep && !justified {
            return Err(
                "R2: every thread rests, yet no sleeper waits for a conflicting holder".to_owned(),
            );
        }
        Ok(())
    }

    fn check_solo(&self) -> Result<(), String> {
        for t in 0..self.threads.len() {
            let mut alone = self.clone();
            for _ in 0..SOLO_STEPS {
                if !matches!(alone.threads[t].activity, Activity::Requesting(_)) {
                    break;
                }
                alone.step(t)?;
            }
            if matches!(alone.threads[t].activity, Activity::Requesting(_)) {
                return Err(format!(
                    "R5: thread {t} did not finish or sleep within {SOLO_STEPS} steps"
                ));
            }
        }
        Ok(())
    }
}

fn actions() -> impl Strategy<Value = Vec<Action>> {
    let thread = 0..THREADS;
    let kind = prop_oneof![Just(Kind::Read), Just(Kind::Write)];
    let action = prop_oneof![
        6 => thread.clone().prop_map(Action::Step),
        3 => (thread.clone(), kind).prop_map(|(t, k)| Action::Begin(t, k)),
        1 => thread.clone().prop_map(Action::Spurious),
        1 => thread.prop_map(Action::Cancel),
    ];
    prop::collection::vec(action, 0..300)
}

fn run_to_rest(world: &mut World, t: usize) -> Result<(), String> {
    for _ in 0..1000 {
        if !matches!(world.threads[t].activity, Activity::Requesting(_)) {
            return Ok(());
        }
        world.apply(Action::Step(t))?;
    }
    Err(format!("thread {t} never rested"))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn random_schedules_keep_every_rule(actions in actions()) {
        let mut world = World::new();
        for action in actions {
            world.apply(action).map_err(TestCaseError::fail)?;
        }
    }
}

#[test]
fn uncontended_lock_and_unlock_stay_quiet() {
    let mut world = World::new();
    world.apply(Action::Begin(0, Kind::Write)).unwrap();
    run_to_rest(&mut world, 0).unwrap();
    assert_eq!(world.threads[0].activity, Activity::Holding(Kind::Write));
    world.apply(Action::Begin(0, Kind::Write)).unwrap();
    run_to_rest(&mut world, 0).unwrap();
    assert_eq!(world.threads[0].activity, Activity::Idle);
}

#[test]
fn writer_waits_for_readers_then_gets_in() {
    let mut world = World::new();
    world.apply(Action::Begin(0, Kind::Read)).unwrap();
    run_to_rest(&mut world, 0).unwrap();
    world.apply(Action::Begin(1, Kind::Read)).unwrap();
    run_to_rest(&mut world, 1).unwrap();
    world.apply(Action::Begin(2, Kind::Write)).unwrap();
    run_to_rest(&mut world, 2).unwrap();
    assert!(matches!(world.threads[2].activity, Activity::Sleeping(..)));
    world.apply(Action::Begin(0, Kind::Read)).unwrap();
    run_to_rest(&mut world, 0).unwrap();
    run_to_rest(&mut world, 2).unwrap();
    assert!(matches!(world.threads[2].activity, Activity::Sleeping(..)));
    world.apply(Action::Begin(1, Kind::Read)).unwrap();
    run_to_rest(&mut world, 1).unwrap();
    run_to_rest(&mut world, 2).unwrap();
    assert_eq!(world.threads[2].activity, Activity::Holding(Kind::Write));
}

#[test]
fn cancelled_waiter_gives_up_and_leaves_the_queue() {
    let mut world = World::new();
    world.apply(Action::Begin(0, Kind::Write)).unwrap();
    run_to_rest(&mut world, 0).unwrap();
    world.apply(Action::Begin(1, Kind::Read)).unwrap();
    run_to_rest(&mut world, 1).unwrap();
    assert!(matches!(world.threads[1].activity, Activity::Sleeping(..)));
    world.apply(Action::Cancel(1)).unwrap();
    run_to_rest(&mut world, 1).unwrap();
    assert_eq!(world.threads[1].activity, Activity::Idle);
    world.apply(Action::Begin(0, Kind::Write)).unwrap();
    run_to_rest(&mut world, 0).unwrap();
    assert_eq!(world.threads[0].activity, Activity::Idle);
}
