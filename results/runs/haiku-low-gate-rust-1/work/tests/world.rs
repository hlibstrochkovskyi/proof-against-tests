use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};
use solution::Machine;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Read,
    Write,
}

fn conflicts(a: Kind, b: Kind) -> bool {
    a == Kind::Write || b == Kind::Write
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    Sound,
    DropWakes,
    LyingCas,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Running,
    Asleep(usize, u32),
}

#[allow(clippy::struct_excessive_bools)]
struct Thread {
    machine: Machine,
    phase: Phase,
    next: Option<String>,
    lock: Option<Kind>,
    open: bool,
    holds: Option<Kind>,
    req_id: u64,
    cancelled: bool,
    free_for_reader: bool,
    quiet: bool,
    unlock_write_pending: bool,
    blockers: Vec<(usize, u64)>,
}

#[derive(Clone, Copy, Debug)]
enum Act {
    Step(usize),
    Start(usize, bool),
    Wake(usize),
    Cancel(usize),
}

struct World {
    fault: Fault,
    mem: [u32; 8],
    threads: Vec<Thread>,
}

fn num(text: &str) -> Result<u32, String> {
    text.parse().map_err(|_| format!("not a number: {text:?}"))
}

fn word(text: &str) -> Result<usize, String> {
    let w = num(text)?;
    usize::try_from(w)
        .ok()
        .filter(|index| *index < 8)
        .ok_or_else(|| format!("word out of range: {w}"))
}

impl World {
    fn new(fault: Fault) -> Self {
        let threads = (1..=6)
            .map(|i| {
                let mut machine = Machine::new();
                let _ = machine.answer(&format!("thread {i}"));
                Thread {
                    machine,
                    phase: Phase::Idle,
                    next: None,
                    lock: None,
                    open: false,
                    holds: None,
                    req_id: 0,
                    cancelled: false,
                    free_for_reader: false,
                    quiet: false,
                    unlock_write_pending: false,
                    blockers: Vec::new(),
                }
            })
            .collect();
        World {
            fault,
            mem: [0; 8],
            threads,
        }
    }

    fn others_busy(&self, t: usize) -> bool {
        self.threads
            .iter()
            .enumerate()
            .any(|(u, th)| u != t && (th.open || th.holds.is_some()))
    }

    fn wake_thread(&mut self, u: usize, reply: &str) {
        self.threads[u].phase = Phase::Running;
        self.threads[u].next = Some(reply.to_owned());
    }

    fn act(&mut self, act: Act) -> Result<(), String> {
        match act {
            Act::Step(t) => self.step(t)?,
            Act::Start(t, write) => self.start(t, write),
            Act::Wake(t) => {
                if let Phase::Asleep(..) = self.threads[t].phase {
                    self.wake_thread(t, "woke");
                }
            }
            Act::Cancel(t) => {
                if let Phase::Asleep(..) = self.threads[t].phase {
                    self.threads[t].cancelled = true;
                    self.wake_thread(t, "cancel");
                }
            }
        }
        self.quiet()
    }

    fn start(&mut self, t: usize, write: bool) {
        if self.threads[t].phase != Phase::Idle {
            return;
        }
        if let Some(held) = self.threads[t].holds {
            let th = &mut self.threads[t];
            th.unlock_write_pending = held == Kind::Write;
            th.holds = None;
            th.open = true;
            th.lock = None;
            th.req_id += 1;
            th.cancelled = false;
            th.phase = Phase::Running;
            th.next = Some("unlock".to_owned());
            return;
        }
        let kind = if write { Kind::Write } else { Kind::Read };
        let writer_present = self.threads.iter().any(|th| {
            (th.lock == Some(Kind::Write) && th.open)
                || th.holds == Some(Kind::Write)
                || th.unlock_write_pending
        });
        let quiet = !self.others_busy(t);
        let blockers: Vec<(usize, u64)> = self
            .threads
            .iter()
            .enumerate()
            .filter(|(u, th)| {
                *u != t
                    && matches!(th.phase, Phase::Asleep(..))
                    && th.lock.is_some_and(|k| conflicts(kind, k))
            })
            .map(|(u, th)| (u, th.req_id))
            .collect();
        for (u, th) in self.threads.iter_mut().enumerate() {
            if write {
                th.free_for_reader = false;
            }
            if u != t {
                th.quiet = false;
            }
        }
        let th = &mut self.threads[t];
        th.req_id += 1;
        th.cancelled = false;
        th.open = true;
        th.lock = Some(kind);
        th.free_for_reader = !writer_present;
        th.quiet = quiet;
        th.blockers = blockers;
        th.phase = Phase::Running;
        th.next = Some(if write { "lock_write" } else { "lock_read" }.to_owned());
    }

    fn step(&mut self, t: usize) -> Result<(), String> {
        if self.threads[t].phase != Phase::Running {
            return Ok(());
        }
        let line = self.threads[t].next.take().unwrap_or_default();
        let out = self.threads[t].machine.answer(&line);
        let words: Vec<&str> = out.split_whitespace().collect();
        match words.as_slice() {
            ["done"] => self.finish(t, true),
            ["gave_up"] => self.finish(t, false),
            ["load", w] => {
                let value = self.mem[word(w)?];
                self.threads[t].next = Some(value.to_string());
                Ok(())
            }
            ["store", w, v] => {
                let value = num(v)?;
                self.mem[word(w)?] = value;
                self.threads[t].next = Some("ok".to_owned());
                Ok(())
            }
            ["cas", w, old, new] => {
                let (w, old, new) = (word(w)?, num(old)?, num(new)?);
                let seen = self.mem[w];
                if seen == old {
                    self.mem[w] = new;
                    let writers_changed = (seen ^ new) & 0x38 != 0;
                    if w == 1 && writers_changed {
                        self.threads[t].unlock_write_pending = false;
                    }
                }
                let reply = if self.fault == Fault::LyingCas {
                    old
                } else {
                    seen
                };
                self.threads[t].next = Some(reply.to_string());
                Ok(())
            }
            ["wait", w, v] => self.wait(t, word(w)?, num(v)?),
            ["wake", w, n] => self.wake(t, word(w)?, num(n)?),
            _ => Err(format!("thread {t} printed {out:?}")),
        }
    }

    fn wait(&mut self, t: usize, w: usize, v: u32) -> Result<(), String> {
        if self.threads[t].quiet {
            return Err(format!(
                "R6: thread {t} used wait while nobody else was busy"
            ));
        }
        if self.mem[w] != v {
            self.threads[t].next = Some("stale".to_owned());
            return Ok(());
        }
        let th = &mut self.threads[t];
        if th.lock == Some(Kind::Read) && th.free_for_reader {
            return Err(format!(
                "R4: reader {t} slept while no writer was in lock_write"
            ));
        }
        th.phase = Phase::Asleep(w, v);
        th.next = None;
        Ok(())
    }

    fn wake(&mut self, t: usize, w: usize, n: u32) -> Result<(), String> {
        if self.threads[t].quiet {
            return Err(format!(
                "R6: thread {t} used wake while nobody else was busy"
            ));
        }
        let mut woken = 0;
        if self.fault != Fault::DropWakes {
            for u in 0..self.threads.len() {
                if woken == n {
                    break;
                }
                let sleeps_on_w = matches!(
                    self.threads[u].phase,
                    Phase::Asleep(sleep_word, _) if sleep_word == w
                );
                if u != t && sleeps_on_w {
                    self.wake_thread(u, "woke");
                    woken += 1;
                }
            }
        }
        self.threads[t].next = Some(woken.to_string());
        Ok(())
    }

    fn finish(&mut self, t: usize, done: bool) -> Result<(), String> {
        if !self.threads[t].open {
            return Err(format!("thread {t} finished a request it did not open"));
        }
        if let Some(kind) = self.threads[t].lock {
            if done {
                for (u, other) in self.threads.iter().enumerate() {
                    if u != t && other.holds.is_some_and(|held| conflicts(kind, held)) {
                        return Err(format!("R1: thread {t} got {kind:?} while {u} holds"));
                    }
                }
                for (u, id) in std::mem::take(&mut self.threads[t].blockers) {
                    let other = &self.threads[u];
                    if other.open && other.req_id == id && !other.cancelled {
                        return Err(format!(
                            "R3: thread {t} got the lock before waiting thread {u}"
                        ));
                    }
                }
                self.threads[t].holds = Some(kind);
            } else if !self.threads[t].cancelled {
                return Err(format!("thread {t} gave up without a cancel"));
            }
        }
        let th = &mut self.threads[t];
        th.blockers.clear();
        th.unlock_write_pending = false;
        th.open = false;
        th.lock = None;
        th.phase = Phase::Idle;
        th.next = None;
        Ok(())
    }

    fn quiet(&self) -> Result<(), String> {
        if self.threads.iter().any(|th| th.phase == Phase::Running) {
            return Ok(());
        }
        let sleepers: Vec<usize> = self
            .threads
            .iter()
            .enumerate()
            .filter(|(_, th)| matches!(th.phase, Phase::Asleep(..)))
            .map(|(u, _)| u)
            .collect();
        if sleepers.is_empty() {
            return Ok(());
        }
        let justified = sleepers.iter().any(|&s| {
            let kind = self.threads[s].lock;
            self.threads.iter().enumerate().any(|(u, holder)| {
                u != s
                    && match (kind, holder.holds) {
                        (Some(k), Some(h)) => conflicts(k, h),
                        _ => false,
                    }
            })
        });
        if justified {
            Ok(())
        } else {
            Err(format!(
                "R2: sleepers {sleepers:?} wait for nobody who conflicts"
            ))
        }
    }

    fn solo(&mut self) -> Result<(), String> {
        for t in 0..self.threads.len() {
            for _ in 0..60 {
                if self.threads[t].phase != Phase::Running {
                    break;
                }
                self.act(Act::Step(t))?;
            }
            if self.threads[t].phase == Phase::Running {
                return Err(format!(
                    "R5: thread {t} neither finished nor slept within 60 steps"
                ));
            }
        }
        Ok(())
    }

    fn drain(&mut self) -> Result<(), String> {
        for _ in 0..20000 {
            let mut progressed = false;
            for t in 0..self.threads.len() {
                match self.threads[t].phase {
                    Phase::Running => {
                        self.act(Act::Step(t))?;
                        progressed = true;
                    }
                    Phase::Asleep(..) => {
                        self.act(Act::Wake(t))?;
                        progressed = true;
                    }
                    Phase::Idle => {
                        if self.threads[t].holds.is_some() {
                            self.act(Act::Start(t, false))?;
                            progressed = true;
                        }
                    }
                }
            }
            if !progressed {
                break;
            }
        }
        let stuck: Vec<usize> = self
            .threads
            .iter()
            .enumerate()
            .filter(|(_, th)| th.phase != Phase::Idle || th.holds.is_some())
            .map(|(u, _)| u)
            .collect();
        if stuck.is_empty() {
            Ok(())
        } else {
            Err(format!("liveness: threads {stuck:?} never finished"))
        }
    }
}

fn run(fault: Fault, acts: &[Act]) -> Result<(), String> {
    let mut world = World::new(fault);
    for &act in acts {
        world.act(act)?;
    }
    world.solo()?;
    world.drain()
}

fn act() -> impl Strategy<Value = Act> {
    prop_oneof![
        6 => (0..6usize).prop_map(Act::Step),
        3 => (0..6usize, any::<bool>()).prop_map(|(t, w)| Act::Start(t, w)),
        1 => (0..6usize).prop_map(Act::Wake),
        2 => (0..6usize).prop_map(Act::Cancel),
    ]
}

fn schedule() -> impl Strategy<Value = Vec<Act>> {
    prop::collection::vec(act(), 0..300)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn random_schedules_keep_every_rule(acts in schedule()) {
        prop_assert_eq!(run(Fault::Sound, &acts), Ok(()));
    }
}

fn assert_caught(fault: Fault) {
    let mut runner = TestRunner::new(Config::with_cases(1000));
    let result = runner.run(&schedule(), |acts| match run(fault, &acts) {
        Ok(()) => Ok(()),
        Err(problem) => Err(TestCaseError::fail(problem)),
    });
    assert!(result.is_err(), "planted fault {fault:?} was not caught");
}

#[test]
fn planted_dropped_wakes_are_caught() {
    assert_caught(Fault::DropWakes);
}

#[test]
fn planted_lying_cas_is_caught() {
    assert_caught(Fault::LyingCas);
}
