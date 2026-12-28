use proptest::prelude::*;
use solution::Machine;

const NUM_THREADS: usize = 8;
const NUM_WORDS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hold {
    None,
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Req {
    LockRead,
    UnlockRead,
    LockWrite,
    UnlockWrite,
}

impl Req {
    fn as_str(self) -> &'static str {
        match self {
            Req::LockRead => "lock_read",
            Req::UnlockRead => "unlock_read",
            Req::LockWrite => "lock_write",
            Req::UnlockWrite => "unlock_write",
        }
    }
}

#[derive(Clone, Debug)]
struct Thread {
    machine: Machine,
    hold: Hold,
    req: Option<Req>,
    pending_op: Option<String>,
    sleeping_on: Option<usize>,
    steps_in_req: usize,
    used_wait_or_wake: bool,
    started_alone: bool,
    saw_writer_active: bool,
}

impl Thread {
    fn new() -> Self {
        Self {
            machine: Machine::new(),
            hold: Hold::None,
            req: None,
            pending_op: None,
            sleeping_on: None,
            steps_in_req: 0,
            used_wait_or_wake: false,
            started_alone: false,
            saw_writer_active: false,
        }
    }
}

#[derive(Clone, Debug)]
struct World {
    words: [u32; NUM_WORDS],
    threads: Vec<Thread>,
    writers_acquired: u64,
    reader_entered_while_writer_asleep: Vec<Option<u64>>,
    r1_violation: Option<String>,
    r2_violation: Option<String>,
    r3_violation: Option<String>,
    r4_violation: Option<String>,
    r5_violation: Option<String>,
    r6_violation: Option<String>,
}

impl World {
    fn new(n_threads: usize) -> Self {
        let mut threads = Vec::with_capacity(n_threads);
        let mut markers = Vec::with_capacity(n_threads);
        for _ in 0..n_threads {
            threads.push(Thread::new());
            markers.push(None);
        }
        Self {
            words: [0; NUM_WORDS],
            threads,
            writers_acquired: 0,
            reader_entered_while_writer_asleep: markers,
            r1_violation: None,
            r2_violation: None,
            r3_violation: None,
            r4_violation: None,
            r5_violation: None,
            r6_violation: None,
        }
    }

    fn any_writer_asleep(&self) -> bool {
        self.threads
            .iter()
            .any(|t| t.req == Some(Req::LockWrite) && t.sleeping_on.is_some())
    }

    fn any_writer_active(&self) -> bool {
        self.threads
            .iter()
            .any(|t| t.req == Some(Req::LockWrite) || t.hold == Hold::Write)
    }

    fn others_quiet(&self, tid: usize) -> bool {
        self.threads
            .iter()
            .enumerate()
            .all(|(i, t)| i == tid || (t.req.is_none() && t.hold == Hold::None))
    }

    fn check_r1(&mut self) {
        let writers = self
            .threads
            .iter()
            .filter(|t| t.hold == Hold::Write)
            .count();
        let readers = self.threads.iter().filter(|t| t.hold == Hold::Read).count();
        if writers > 1 || (writers == 1 && readers > 0) {
            self.r1_violation = Some(format!("writers={writers} readers={readers}"));
        }
    }

    fn start_req(&mut self, tid: usize, req: Req) {
        if !self.others_quiet(tid) {
            for t in &mut self.threads {
                t.started_alone = false;
            }
        }
        let alone = self.others_quiet(tid);
        let writer_asleep = self.any_writer_asleep();
        let writer_active = self.any_writer_active() || req == Req::LockWrite;
        if req == Req::LockWrite {
            for other in &mut self.threads {
                other.saw_writer_active = true;
            }
        }
        let Some(t) = self.threads.get_mut(tid) else {
            return;
        };
        if t.req.is_some() {
            return;
        }
        match req {
            Req::LockRead | Req::LockWrite => {
                if t.hold != Hold::None {
                    return;
                }
            }
            Req::UnlockRead => {
                if t.hold != Hold::Read {
                    return;
                }
                t.hold = Hold::None;
            }
            Req::UnlockWrite => {
                if t.hold != Hold::Write {
                    return;
                }
                t.hold = Hold::None;
            }
        }
        t.req = Some(req);
        t.steps_in_req = 0;
        t.used_wait_or_wake = false;
        t.started_alone = alone;
        t.saw_writer_active = writer_active;
        if req == Req::LockRead
            && writer_asleep
            && let Some(m) = self.reader_entered_while_writer_asleep.get_mut(tid)
        {
            *m = Some(self.writers_acquired);
        } else if req == Req::LockRead
            && let Some(m) = self.reader_entered_while_writer_asleep.get_mut(tid)
        {
            *m = None;
        }
        let op = t.machine.answer(req.as_str());
        t.pending_op = Some(op);
    }

    fn step_thread(&mut self, tid: usize, spurious_wake: bool) {
        let Some(op_str) = self.threads.get_mut(tid).and_then(|t| t.pending_op.take()) else {
            return;
        };
        let parts: Vec<&str> = op_str.split(' ').collect();
        let Some(cmd) = parts.first().copied() else {
            return;
        };

        if let Some(t) = self.threads.get_mut(tid) {
            t.steps_in_req += 1;
            if t.steps_in_req > 40 {
                self.r5_violation = Some(format!("thread {tid} exceeded 40 steps on {op_str}"));
            }
        }

        match cmd {
            "done" => {
                let mut acquired_write = false;
                let mut acquired_read = false;
                let mut quiet_violated = false;
                if let Some(t) = self.threads.get_mut(tid) {
                    match t.req {
                        Some(Req::LockRead) => {
                            t.hold = Hold::Read;
                            acquired_read = true;
                        }
                        Some(Req::LockWrite) => {
                            t.hold = Hold::Write;
                            acquired_write = true;
                        }
                        Some(Req::UnlockRead | Req::UnlockWrite) | None => {}
                    }
                    if t.started_alone && t.used_wait_or_wake {
                        quiet_violated = true;
                    }
                    t.req = None;
                    t.sleeping_on = None;
                    t.steps_in_req = 0;
                    t.used_wait_or_wake = false;
                    t.started_alone = false;
                }
                if quiet_violated {
                    self.r6_violation = Some(format!("thread {tid} used wait/wake when free"));
                }
                if acquired_write {
                    self.writers_acquired += 1;
                }
                if acquired_read
                    && let Some(Some(mark)) =
                        self.reader_entered_while_writer_asleep.get(tid).copied()
                    && self.writers_acquired == mark
                {
                    self.r4_violation = Some(format!(
                        "reader {tid} acquired before any writer after writer slept"
                    ));
                }
                if acquired_read
                    && let Some(m) = self.reader_entered_while_writer_asleep.get_mut(tid)
                {
                    *m = None;
                }
                self.check_r1();
            }
            "load" => {
                let w = parse_idx(parts.get(1).copied());
                let val = self.words.get(w).copied().unwrap_or(0);
                if let Some(t) = self.threads.get_mut(tid) {
                    let next = t.machine.answer(&val.to_string());
                    t.pending_op = Some(next);
                }
            }
            "store" => {
                let w = parse_idx(parts.get(1).copied());
                let v = parse_u32(parts.get(2).copied());
                if let Some(slot) = self.words.get_mut(w) {
                    *slot = v;
                }
                if let Some(t) = self.threads.get_mut(tid) {
                    let next = t.machine.answer("ok");
                    t.pending_op = Some(next);
                }
            }
            "cas" => {
                let w = parse_idx(parts.get(1).copied());
                let old = parse_u32(parts.get(2).copied());
                let new_v = parse_u32(parts.get(3).copied());
                let seen = if let Some(slot) = self.words.get_mut(w) {
                    let prev = *slot;
                    if prev == old {
                        *slot = new_v;
                    }
                    prev
                } else {
                    0
                };
                if let Some(t) = self.threads.get_mut(tid) {
                    let next = t.machine.answer(&seen.to_string());
                    t.pending_op = Some(next);
                }
            }
            "add" => {
                let w = parse_idx(parts.get(1).copied());
                let d = parse_u32(parts.get(2).copied());
                let seen = if let Some(slot) = self.words.get_mut(w) {
                    let prev = *slot;
                    *slot = prev.wrapping_add(d);
                    prev
                } else {
                    0
                };
                if let Some(t) = self.threads.get_mut(tid) {
                    let next = t.machine.answer(&seen.to_string());
                    t.pending_op = Some(next);
                }
            }
            "wait" => {
                let w = parse_idx(parts.get(1).copied());
                let v = parse_u32(parts.get(2).copied());
                let is_reader_no_writer = self
                    .threads
                    .get(tid)
                    .is_some_and(|t| t.req == Some(Req::LockRead) && !t.saw_writer_active)
                    && !self.any_writer_active();
                if let Some(t) = self.threads.get_mut(tid) {
                    t.used_wait_or_wake = true;
                    if t.started_alone {
                        self.r6_violation = Some(format!("thread {tid} called wait when free"));
                    }
                }
                if is_reader_no_writer {
                    self.r3_violation =
                        Some(format!("reader {tid} called wait while no writer active"));
                }
                let cur = self.words.get(w).copied().unwrap_or(0);
                if cur != v {
                    if let Some(t) = self.threads.get_mut(tid) {
                        let next = t.machine.answer("stale");
                        t.pending_op = Some(next);
                    }
                } else if spurious_wake {
                    if let Some(t) = self.threads.get_mut(tid) {
                        let next = t.machine.answer("woke");
                        t.pending_op = Some(next);
                    }
                } else if let Some(t) = self.threads.get_mut(tid) {
                    t.sleeping_on = Some(w);
                    t.steps_in_req = 0;
                }
            }
            "wake" => {
                let w = parse_idx(parts.get(1).copied());
                let n = parse_usize(parts.get(2).copied());
                if let Some(t) = self.threads.get_mut(tid) {
                    t.used_wait_or_wake = true;
                    if t.started_alone {
                        self.r6_violation = Some(format!("thread {tid} called wake when free"));
                    }
                }
                let mut count = 0usize;
                for t in &mut self.threads {
                    if count >= n {
                        break;
                    }
                    if t.sleeping_on == Some(w) {
                        t.sleeping_on = None;
                        let next = t.machine.answer("woke");
                        t.pending_op = Some(next);
                        count += 1;
                    }
                }
                if let Some(t) = self.threads.get_mut(tid) {
                    let next = t.machine.answer(&count.to_string());
                    t.pending_op = Some(next);
                }
            }
            _ => {}
        }
    }

    fn drain_awake(&mut self, max_steps: usize) {
        for _ in 0..max_steps {
            let next_tid = self
                .threads
                .iter()
                .position(|t| t.pending_op.is_some() && t.sleeping_on.is_none());
            if let Some(tid) = next_tid {
                self.step_thread(tid, false);
            } else {
                let holder = self.threads.iter().position(|t| t.hold != Hold::None);
                if let Some(tid) = holder {
                    let hold = self.threads.get(tid).map_or(Hold::None, |t| t.hold);
                    match hold {
                        Hold::Read => self.start_req(tid, Req::UnlockRead),
                        Hold::Write => self.start_req(tid, Req::UnlockWrite),
                        Hold::None => break,
                    }
                } else {
                    break;
                }
            }
        }
        let any_sleeping = self.threads.iter().any(|t| t.sleeping_on.is_some());
        let any_awake_busy = self
            .threads
            .iter()
            .any(|t| t.sleeping_on.is_none() && (t.req.is_some() || t.hold != Hold::None));
        if !any_awake_busy && any_sleeping {
            let info: Vec<String> = self
                .threads
                .iter()
                .enumerate()
                .filter(|(_, t)| t.sleeping_on.is_some())
                .map(|(i, t)| format!("t{i}={:?}/{:?}", t.req, t.sleeping_on))
                .collect();
            self.r2_violation = Some(format!(
                "words={:?} sleeping={}",
                self.words,
                info.join(",")
            ));
        }
    }
}

fn parse_idx(s: Option<&str>) -> usize {
    s.and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0)
        .min(NUM_WORDS - 1)
}

fn parse_u32(s: Option<&str>) -> u32 {
    s.and_then(|v| v.parse::<u32>().ok()).unwrap_or(0)
}

fn parse_usize(s: Option<&str>) -> usize {
    s.and_then(|v| v.parse::<usize>().ok()).unwrap_or(0)
}

#[derive(Clone, Copy, Debug)]
enum Action {
    Step { tid: usize, spurious: bool },
    StartRead(usize),
    StartWrite(usize),
    StartUnlock(usize),
}

fn actions_strategy(n_threads: usize) -> impl Strategy<Value = Vec<Action>> {
    let act = prop_oneof![
        (0..n_threads, any::<bool>()).prop_map(|(tid, spurious)| Action::Step { tid, spurious }),
        (0..n_threads).prop_map(Action::StartRead),
        (0..n_threads).prop_map(Action::StartWrite),
        (0..n_threads).prop_map(Action::StartUnlock),
    ];
    prop::collection::vec(act, 0..160)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn random_schedules_respect_all_rules(actions in actions_strategy(4)) {
        let mut world = World::new(4);
        for action in actions {
            match action {
                Action::Step { tid, spurious } => world.step_thread(tid, spurious),
                Action::StartRead(tid) => world.start_req(tid, Req::LockRead),
                Action::StartWrite(tid) => world.start_req(tid, Req::LockWrite),
                Action::StartUnlock(tid) => {
                    let hold = world.threads.get(tid).map_or(Hold::None, |t| t.hold);
                    match hold {
                        Hold::Read => world.start_req(tid, Req::UnlockRead),
                        Hold::Write => world.start_req(tid, Req::UnlockWrite),
                        Hold::None => {}
                    }
                }
            }
            prop_assert_eq!(world.r1_violation.clone(), None);
            prop_assert_eq!(world.r3_violation.clone(), None);
            prop_assert_eq!(world.r4_violation.clone(), None);
            prop_assert_eq!(world.r5_violation.clone(), None);
            prop_assert_eq!(world.r6_violation.clone(), None);
        }
        world.drain_awake(400);
        prop_assert_eq!(world.r1_violation, None);
        prop_assert_eq!(world.r2_violation, None);
        prop_assert_eq!(world.r3_violation, None);
        prop_assert_eq!(world.r4_violation, None);
        prop_assert_eq!(world.r5_violation, None);
        prop_assert_eq!(world.r6_violation, None);
    }
}

#[test]
fn quiet_when_free_all_operations() {
    let mut world = World::new(NUM_THREADS);
    for req_pair in [
        (Req::LockRead, Req::UnlockRead),
        (Req::LockWrite, Req::UnlockWrite),
    ] {
        world.start_req(0, req_pair.0);
        world.drain_awake(40);
        world.start_req(0, req_pair.1);
        world.drain_awake(40);
        assert_eq!(world.r6_violation, None);
        assert_eq!(world.r2_violation, None);
    }
}

#[test]
fn readers_share_without_waiting() {
    let mut world = World::new(4);
    for tid in 0..4 {
        world.start_req(tid, Req::LockRead);
    }
    for _ in 0..100 {
        let next_tid = world
            .threads
            .iter()
            .position(|t| t.pending_op.is_some() && t.sleeping_on.is_none());
        if let Some(tid) = next_tid {
            world.step_thread(tid, false);
        } else {
            break;
        }
    }
    for t in &world.threads {
        assert_eq!(t.hold, Hold::Read);
    }
    assert_eq!(world.r1_violation, None);
    assert_eq!(world.r3_violation, None);
    world.drain_awake(100);
    assert_eq!(world.r2_violation, None);
}
