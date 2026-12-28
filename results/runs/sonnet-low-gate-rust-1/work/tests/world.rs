use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};

use proptest::prelude::*;
use solution::state::{Holders, Id, Mode, State, Waiter};
use solution::{Fair, Machine, Park, Policy};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Rule {
    R1,
    R2,
    R3,
    R4,
    R5,
    R6,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Op {
    Load(usize),
    Cas(usize, u32, u32),
    Wait(usize, u32),
    Wake(usize, u32),
    Done,
    GaveUp,
}

fn parse(line: &str) -> Op {
    let mut words = line.split(' ');
    let name = words.next().unwrap();
    let args: Vec<u32> = words.map(|w| w.parse().unwrap()).collect();
    let at = |i: usize| usize::try_from(args[i]).unwrap();
    let op = match name {
        "load" => Op::Load(at(0)),
        "cas" => Op::Cas(at(0), args[1], args[2]),
        "wait" => Op::Wait(at(0), args[1]),
        "wake" => Op::Wake(at(0), args[1]),
        "done" => Op::Done,
        "gave_up" => Op::GaveUp,
        other => panic!("unknown output {other}"),
    };
    let expected = match op {
        Op::Load(_) => 1,
        Op::Cas(..) => 3,
        Op::Wait(..) | Op::Wake(..) => 2,
        Op::Done | Op::GaveUp => 0,
    };
    assert_eq!(args.len(), expected, "bad output {line}");
    op
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Request {
    Lock(Mode),
    Unlock(Mode),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Activity {
    Between(Option<Mode>),
    Running(Request, Op),
    Asleep(Mode, usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Thread<P: Policy> {
    machine: Machine<P>,
    activity: Activity,
    cancelled: bool,
    contended: bool,
    published: bool,
    ahead: u8,
}

#[derive(Clone, Copy, Debug)]
enum Act {
    Start(usize, Mode),
    Step(usize),
    Spurious(usize),
    Cancel(usize),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct World<P: Policy> {
    memory: [u32; 8],
    threads: Vec<Thread<P>>,
}

fn conflict(a: Mode, b: Mode) -> bool {
    a == Mode::Write || b == Mode::Write
}

impl<P: Policy + Copy> World<P> {
    fn new(count: usize) -> Self {
        let threads = (1..=count)
            .map(|i| {
                let mut machine = Machine::<P>::default();
                assert_eq!(machine.answer(&format!("thread {i}")), "done");
                Thread {
                    machine,
                    activity: Activity::Between(None),
                    cancelled: false,
                    contended: false,
                    published: false,
                    ahead: 0,
                }
            })
            .collect();
        World {
            memory: [0; 8],
            threads,
        }
    }

    fn enabled(&self, act: Act) -> bool {
        match act {
            Act::Start(t, _) => matches!(self.threads[t].activity, Activity::Between(_)),
            Act::Step(t) => matches!(self.threads[t].activity, Activity::Running(..)),
            Act::Spurious(t) | Act::Cancel(t) => {
                matches!(self.threads[t].activity, Activity::Asleep(..))
            }
        }
    }

    fn acts(&self) -> Vec<Act> {
        let mut acts = Vec::new();
        for (t, thread) in self.threads.iter().enumerate() {
            match thread.activity {
                Activity::Between(None) => {
                    acts.extend([Act::Start(t, Mode::Read), Act::Start(t, Mode::Write)]);
                }
                Activity::Between(Some(mode)) => acts.push(Act::Start(t, mode)),
                Activity::Running(..) => acts.push(Act::Step(t)),
                Activity::Asleep(..) => acts.extend([Act::Spurious(t), Act::Cancel(t)]),
            }
        }
        acts
    }

    fn holds(&self, t: usize) -> Option<Mode> {
        match self.threads[t].activity {
            Activity::Between(held) => held,
            Activity::Running(..) | Activity::Asleep(..) => None,
        }
    }

    fn busy(&self, t: usize) -> bool {
        self.threads[t].activity != Activity::Between(None)
    }

    fn feed(&mut self, t: usize, request: Request, reply: &str) {
        let op = parse(&self.threads[t].machine.answer(reply));
        self.threads[t].activity = Activity::Running(request, op);
    }

    fn start(&mut self, t: usize, mode: Mode) {
        let (request, line) = match self.holds(t) {
            Some(held) => (Request::Unlock(held), "unlock"),
            None if mode == Mode::Read => (Request::Lock(mode), "lock_read"),
            None => (Request::Lock(mode), "lock_write"),
        };
        let mut ahead = 0;
        if let Request::Lock(mine) = request {
            for (a, other) in self.threads.iter().enumerate() {
                if let Activity::Asleep(theirs, _) = other.activity
                    && conflict(mine, theirs)
                {
                    ahead |= 1 << a;
                }
            }
        }
        let contended = (0..self.threads.len()).any(|o| o != t && self.busy(o));
        for (o, other) in self.threads.iter_mut().enumerate() {
            other.contended |= o != t;
        }
        let thread = &mut self.threads[t];
        thread.contended = contended;
        thread.cancelled = false;
        thread.published = false;
        thread.ahead = ahead;
        self.feed(t, request, line);
    }

    fn forget(&mut self, a: usize) {
        for thread in &mut self.threads {
            thread.ahead &= !(1 << a);
        }
    }

    fn settle(&mut self, t: usize, held: Option<Mode>) {
        let thread = &mut self.threads[t];
        thread.activity = Activity::Between(held);
        thread.contended = false;
        thread.published = false;
        thread.cancelled = false;
        thread.ahead = 0;
    }

    fn step(&mut self, t: usize) -> Result<(), Rule> {
        let Activity::Running(request, op) = self.threads[t].activity else {
            panic!("not running");
        };
        if matches!(op, Op::Wait(..) | Op::Wake(..)) && !self.threads[t].contended {
            return Err(Rule::R6);
        }
        match op {
            Op::Load(w) => {
                let value = self.memory[w].to_string();
                self.feed(t, request, &value);
            }
            Op::Cas(w, old, new) => {
                let seen = self.memory[w];
                if seen == old {
                    self.memory[w] = new;
                    self.threads[t].published = true;
                }
                self.feed(t, request, &seen.to_string());
            }
            Op::Wait(w, v) => {
                assert!(!self.threads[t].cancelled, "wait after cancel");
                let Request::Lock(mode) = request else {
                    panic!("unlock waits");
                };
                if self.memory[w] == v {
                    self.threads[t].activity = Activity::Asleep(mode, w);
                } else {
                    self.feed(t, request, "stale");
                }
            }
            Op::Wake(w, n) => {
                let mut woken = 0;
                for s in 0..self.threads.len() {
                    if let Activity::Asleep(mode, at) = self.threads[s].activity
                        && at == w
                        && woken < n
                    {
                        woken += 1;
                        self.feed(s, Request::Lock(mode), "woke");
                    }
                }
                self.feed(t, request, &woken.to_string());
            }
            Op::Done => match request {
                Request::Lock(mode) => {
                    if self.threads[t].ahead != 0 {
                        return Err(Rule::R3);
                    }
                    self.settle(t, Some(mode));
                    self.forget(t);
                }
                Request::Unlock(_) => self.settle(t, None),
            },
            Op::GaveUp => {
                assert!(self.threads[t].cancelled, "gave up without cancel");
                self.settle(t, None);
            }
        }
        Ok(())
    }

    fn apply(&mut self, act: Act) -> Result<(), Rule> {
        if !self.enabled(act) {
            return Ok(());
        }
        match act {
            Act::Start(t, mode) => self.start(t, mode),
            Act::Step(t) => self.step(t)?,
            Act::Spurious(t) | Act::Cancel(t) => {
                let Activity::Asleep(mode, _) = self.threads[t].activity else {
                    return Ok(());
                };
                let reply = if matches!(act, Act::Cancel(_)) {
                    self.threads[t].cancelled = true;
                    self.forget(t);
                    "cancel"
                } else {
                    "woke"
                };
                self.feed(t, Request::Lock(mode), reply);
            }
        }
        Ok(())
    }

    fn solo(&self, t: usize) -> (World<P>, Result<(), Rule>) {
        let mut world = self.clone();
        for _ in 0..60 {
            if !matches!(world.threads[t].activity, Activity::Running(..)) {
                return (world, Ok(()));
            }
            if let Err(rule) = world.step(t) {
                return (world, Err(rule));
            }
        }
        let stopped = !matches!(world.threads[t].activity, Activity::Running(..));
        (world, if stopped { Ok(()) } else { Err(Rule::R5) })
    }

    fn exclusion(&self) -> Result<(), Rule> {
        let held: Vec<Mode> = (0..self.threads.len())
            .filter_map(|t| self.holds(t))
            .collect();
        if held.len() > 1 && held.contains(&Mode::Write) {
            return Err(Rule::R1);
        }
        Ok(())
    }

    fn no_idle_sleep(&self) -> Result<(), Rule> {
        let all_stopped = self
            .threads
            .iter()
            .all(|t| !matches!(t.activity, Activity::Running(..)));
        let mut sleepers = self.threads.iter().filter_map(|t| match t.activity {
            Activity::Asleep(mode, _) => Some(mode),
            Activity::Between(_) | Activity::Running(..) => None,
        });
        let justified = |mine| {
            (0..self.threads.len())
                .filter_map(|t| self.holds(t))
                .any(|held| conflict(mine, held))
        };
        let any_sleeper = sleepers.clone().next().is_some();
        if all_stopped && any_sleeper && !sleepers.any(justified) {
            return Err(Rule::R2);
        }
        Ok(())
    }

    fn writer_present(&self) -> bool {
        self.threads.iter().any(|t| match t.activity {
            Activity::Between(held) => held == Some(Mode::Write),
            Activity::Running(Request::Lock(mode), _) | Activity::Asleep(mode, _) => {
                mode == Mode::Write
            }
            Activity::Running(Request::Unlock(mode), _) => mode == Mode::Write && !t.published,
        })
    }

    fn readers_share(&self) -> Result<(), Rule> {
        if self.writer_present() {
            return Ok(());
        }
        let waking = self.threads.iter().any(|t| {
            matches!(
                t.activity,
                Activity::Running(Request::Unlock(Mode::Write), Op::Wake(..))
            )
        });
        for t in 0..self.threads.len() {
            let mut world = self.clone();
            match self.threads[t].activity {
                Activity::Between(None) => world.start(t, Mode::Read),
                Activity::Running(Request::Lock(Mode::Read), _) => {}
                Activity::Asleep(Mode::Read, _) if !waking => return Err(Rule::R4),
                Activity::Between(Some(_)) | Activity::Running(..) | Activity::Asleep(..) => {
                    continue;
                }
            }
            let (end, result) = world.solo(t);
            result?;
            let finished = matches!(end.threads[t].activity, Activity::Between(Some(Mode::Read)))
                || (self.threads[t].cancelled
                    && end.threads[t].activity == Activity::Between(None));
            if !finished {
                return Err(Rule::R4);
            }
        }
        Ok(())
    }

    fn check(&self, only: Option<Rule>) -> Result<(), Rule> {
        let wanted = |rule| only.is_none_or(|o| o == rule);
        if wanted(Rule::R1) {
            self.exclusion()?;
        }
        if wanted(Rule::R2) {
            self.no_idle_sleep()?;
        }
        if wanted(Rule::R4) {
            self.readers_share()?;
        }
        if wanted(Rule::R5) {
            for t in 0..self.threads.len() {
                self.solo(t).1?;
            }
        }
        Ok(())
    }
}

fn fingerprint<T: Hash>(value: &T) -> (u64, u64) {
    let mut first = DefaultHasher::new();
    value.hash(&mut first);
    let mut second = DefaultHasher::new();
    0x5eed_u64.hash(&mut second);
    value.hash(&mut second);
    (first.finish(), second.finish())
}

fn explore<P: Policy + Copy + Eq + Hash>(count: usize, only: Option<Rule>) -> Result<usize, Rule> {
    let relevant = |rule| only.is_none_or(|o| o == rule);
    let start = World::<P>::new(count);
    let mut seen = HashSet::from([fingerprint(&start)]);
    let mut stack = vec![start];
    while let Some(world) = stack.pop() {
        if let Err(rule) = world.check(only)
            && relevant(rule)
        {
            return Err(rule);
        }
        for act in world.acts() {
            let mut next = world.clone();
            match next.apply(act) {
                Err(rule) if relevant(rule) => return Err(rule),
                Err(_) => continue,
                Ok(()) => {}
            }
            if seen.insert(fingerprint(&next)) {
                assert!(seen.len() <= 5_000_000, "state space over the limit");
                stack.push(next);
            }
        }
    }
    Ok(seen.len())
}

#[test]
fn every_schedule_of_two_and_three_threads() {
    for count in [2, 3] {
        let states = explore::<Fair>(count, None);
        println!("{count} threads: {states:?}");
        assert!(states.is_ok(), "{count} threads: {states:?}");
    }
}

fn act() -> impl Strategy<Value = Act> {
    let t = 0..6_usize;
    let mode = prop_oneof![3 => Just(Mode::Read), 2 => Just(Mode::Write)];
    prop_oneof![
        4 => (t.clone(), mode).prop_map(|(t, m)| Act::Start(t, m)),
        12 => t.clone().prop_map(Act::Step),
        1 => t.clone().prop_map(Act::Spurious),
        1 => t.prop_map(Act::Cancel),
    ]
}

fn run<P: Policy + Copy>(acts: &[Act]) -> Result<(), Rule> {
    let mut world = World::<P>::new(6);
    for &act in acts {
        world.apply(act)?;
        world.check(None)?;
    }
    for _ in 0..2000 {
        let running = (0..6).find(|&t| world.enabled(Act::Step(t)));
        let Some(t) = running else {
            let holder = (0..6).find(|&t| world.holds(t).is_some());
            let Some(t) = holder else {
                return world.check(None);
            };
            world.apply(Act::Start(t, Mode::Read))?;
            continue;
        };
        world.apply(Act::Step(t))?;
        world.check(None)?;
    }
    Err(Rule::R2)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4000))]

    #[test]
    fn random_schedules_of_six_threads(acts in prop::collection::vec(act(), 0..400)) {
        prop_assert_eq!(run::<Fair>(&acts), Ok(()));
    }

    #[test]
    fn state_words_survive_a_round_trip(
        order in Just(Id::ALL.to_vec()).prop_shuffle(),
        writes in prop::collection::vec(any::<bool>(), 6),
        queued in 0..=6_usize,
        writer in any::<bool>(),
    ) {
        let mut state = State::decode(0);
        for (&id, &write) in order.iter().zip(&writes).take(queued) {
            let mode = if write { Mode::Write } else { Mode::Read };
            state.queue.push(Waiter { id, mode });
        }
        for &id in order.iter().skip(queued) {
            state.holders = if writer && state.holders == Holders::Free {
                Holders::Writer(id)
            } else {
                state.holders.with_reader(id)
            };
        }
        prop_assert_eq!(State::decode(state.encode()), state);
    }
}

macro_rules! mutant {
    ($name:ident, $($body:tt)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        struct $name;
        impl Policy for $name {
            $($body)*
        }
    };
}

mutant!(
    WriterIgnoresReaders,
    fn arrive(state: &mut State, waiter: Waiter) {
        if waiter.mode == Mode::Write && matches!(state.holders, Holders::Readers(_)) {
            state.holders = Holders::Writer(waiter.id);
        } else {
            state.queue.push(waiter);
            state.admit();
        }
    }
);

mutant!(
    NeverWakes,
    fn must_wake(_: &State, _: &State) -> bool {
        false
    }
);

mutant!(
    ReadersBarge,
    fn arrive(state: &mut State, waiter: Waiter) {
        if waiter.mode == Mode::Read && !matches!(state.holders, Holders::Writer(_)) {
            state.holders = state.holders.with_reader(waiter.id);
        } else {
            state.queue.push(waiter);
            state.admit();
        }
    }
);

mutant!(
    OneAtATime,
    fn arrive(state: &mut State, waiter: Waiter) {
        state.queue.push(waiter);
        if state.holders == Holders::Free {
            state.admit();
        }
    }
);

mutant!(
    Spins,
    fn park() -> Park {
        Park::Poll
    }
);

mutant!(
    AlwaysWakes,
    fn must_wake(_: &State, _: &State) -> bool {
        true
    }
);

mutant!(
    CancelForgetsToAdmit,
    fn leave(state: &mut State, id: Id) {
        state.queue.remove(id);
    }
);

fn caught<P: Policy + Copy + Eq + Hash>(rule: Rule) {
    assert_eq!(explore::<P>(3, Some(rule)), Err(rule));
}

#[test]
fn each_check_catches_its_planted_bug() {
    caught::<WriterIgnoresReaders>(Rule::R1);
    caught::<NeverWakes>(Rule::R2);
    caught::<CancelForgetsToAdmit>(Rule::R2);
    caught::<ReadersBarge>(Rule::R3);
    caught::<OneAtATime>(Rule::R4);
    caught::<Spins>(Rule::R5);
    caught::<AlwaysWakes>(Rule::R6);
}
