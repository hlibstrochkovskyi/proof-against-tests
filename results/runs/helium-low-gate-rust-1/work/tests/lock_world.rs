use proptest::prelude::*;
use solution::Machine;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReqKind {
    Read,
    Write,
    Unlock,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ThreadState {
    Idle,
    Running {
        kind: ReqKind,
        steps: usize,
        quiet_required: bool,
        readers_share_required: bool,
    },
    Sleeping {
        kind: ReqKind,
        word: usize,
        quiet_required: bool,
        readers_share_required: bool,
    },
}

#[derive(Clone, Debug)]
struct Thread {
    machine: Machine,
    state: ThreadState,
    holding: Option<ReqKind>,
    blocked_by: [bool; 6],
    cancelled: bool,
    next_input: String,
    seen_wait_in_req: bool,
    seen_wake_in_req: bool,
}

impl Thread {
    fn new(tid: u8) -> Self {
        let mut machine = Machine::new();
        let reply = machine.answer(&format!("thread {tid}"));
        assert_eq!(reply, "done");
        Self {
            machine,
            state: ThreadState::Idle,
            holding: None,
            blocked_by: [false; 6],
            cancelled: false,
            next_input: String::new(),
            seen_wait_in_req: false,
            seen_wake_in_req: false,
        }
    }
}

#[derive(Clone, Debug)]
struct World {
    mem: [u32; 8],
    threads: Vec<Thread>,
    violations: Vec<String>,
}

impl World {
    fn new(n_threads: usize) -> Self {
        let mut threads = Vec::with_capacity(n_threads);
        for i in 1..=n_threads {
            let tid = u8::try_from(i).unwrap_or(1);
            threads.push(Thread::new(tid));
        }
        Self {
            mem: [0; 8],
            threads,
            violations: Vec::new(),
        }
    }

    fn conflicts(a: ReqKind, b: ReqKind) -> bool {
        matches!((a, b), (ReqKind::Write, _) | (_, ReqKind::Write))
    }

    fn check_r1(&mut self) {
        let mut writers = 0_usize;
        let mut readers = 0_usize;
        for t in &self.threads {
            match t.holding {
                Some(ReqKind::Write) => writers += 1,
                Some(ReqKind::Read) => readers += 1,
                Some(ReqKind::Unlock) | None => {}
            }
        }
        if writers > 1 || (writers == 1 && readers > 0) {
            self.violations.push("R1".to_owned());
        }
    }

    fn check_r2(&mut self) {
        let all_quiet = self
            .threads
            .iter()
            .all(|t| matches!(t.state, ThreadState::Idle | ThreadState::Sleeping { .. }));
        if !all_quiet {
            return;
        }
        let sleepers: Vec<ReqKind> = self
            .threads
            .iter()
            .filter_map(|t| match t.state {
                ThreadState::Sleeping { kind, .. } => Some(kind),
                ThreadState::Idle | ThreadState::Running { .. } => None,
            })
            .collect();
        if sleepers.is_empty() {
            return;
        }
        let has_conflicting_holder = sleepers.iter().any(|&sk| {
            self.threads
                .iter()
                .filter_map(|t| t.holding)
                .any(|hk| Self::conflicts(sk, hk))
        });
        if !has_conflicting_holder {
            self.violations.push("R2".to_owned());
        }
    }

    fn start_request(&mut self, idx: usize, kind: ReqKind) {
        let Some(thread) = self.threads.get(idx) else {
            return;
        };
        if !matches!(thread.state, ThreadState::Idle) {
            return;
        }
        match kind {
            ReqKind::Read | ReqKind::Write => {
                if thread.holding.is_some() {
                    return;
                }
            }
            ReqKind::Unlock => {
                if thread.holding.is_none() {
                    return;
                }
            }
        }

        let quiet_required = self.threads.iter().enumerate().all(|(i, t)| {
            i == idx || (matches!(t.state, ThreadState::Idle) && t.holding.is_none())
        });

        let readers_share_required = kind == ReqKind::Read
            && self.threads.iter().all(|t| {
                t.holding != Some(ReqKind::Write)
                    && !matches!(
                        t.state,
                        ThreadState::Running {
                            kind: ReqKind::Write | ReqKind::Unlock,
                            ..
                        } | ThreadState::Sleeping {
                            kind: ReqKind::Write,
                            ..
                        }
                    )
            });

        let mut blocked_by = [false; 6];
        if matches!(kind, ReqKind::Read | ReqKind::Write) {
            for (other_idx, other) in self.threads.iter().enumerate() {
                if other_idx != idx
                    && let ThreadState::Sleeping {
                        kind: other_kind, ..
                    } = other.state
                    && Self::conflicts(kind, other_kind)
                    && let Some(slot) = blocked_by.get_mut(other_idx)
                {
                    *slot = true;
                }
            }
        }

        for (other_idx, other) in self.threads.iter_mut().enumerate() {
            if other_idx != idx {
                match &mut other.state {
                    ThreadState::Running {
                        quiet_required,
                        readers_share_required,
                        ..
                    }
                    | ThreadState::Sleeping {
                        quiet_required,
                        readers_share_required,
                        ..
                    } => {
                        *quiet_required = false;
                        if kind == ReqKind::Write {
                            *readers_share_required = false;
                        }
                    }
                    ThreadState::Idle => {}
                }
            }
        }

        if let Some(t) = self.threads.get_mut(idx) {
            if kind == ReqKind::Unlock {
                t.holding = None;
            }
            t.blocked_by = blocked_by;
            t.cancelled = false;
            t.seen_wait_in_req = false;
            t.seen_wake_in_req = false;
            t.next_input = match kind {
                ReqKind::Read => "lock_read".to_owned(),
                ReqKind::Write => "lock_write".to_owned(),
                ReqKind::Unlock => "unlock".to_owned(),
            };
            t.state = ThreadState::Running {
                kind,
                steps: 0,
                quiet_required,
                readers_share_required,
            };
        }
    }

    fn step_thread(&mut self, idx: usize) {
        let (kind, steps, quiet_required, readers_share_required, input) =
            match self.threads.get(idx) {
                Some(t) => match t.state {
                    ThreadState::Running {
                        kind,
                        steps,
                        quiet_required,
                        readers_share_required,
                    } => (
                        kind,
                        steps,
                        quiet_required,
                        readers_share_required,
                        t.next_input.clone(),
                    ),
                    ThreadState::Idle | ThreadState::Sleeping { .. } => return,
                },
                None => return,
            };

        if steps >= 60 {
            self.violations.push("R5".to_owned());
            return;
        }

        let out = match self.threads.get_mut(idx) {
            Some(t) => t.machine.answer(&input),
            None => return,
        };
        let parts: Vec<&str> = out.split(' ').collect();
        match parts.as_slice() {
            ["load", w_str] => {
                let w = w_str.parse::<usize>().unwrap_or(0);
                let val = self.mem.get(w).copied().unwrap_or(0);
                if let Some(t) = self.threads.get_mut(idx) {
                    t.next_input = val.to_string();
                    t.state = ThreadState::Running {
                        kind,
                        steps: steps + 1,
                        quiet_required,
                        readers_share_required,
                    };
                }
            }
            ["store", w_str, v_str] => {
                let w = w_str.parse::<usize>().unwrap_or(0);
                let v = v_str.parse::<u32>().unwrap_or(0);
                if let Some(slot) = self.mem.get_mut(w) {
                    *slot = v;
                }
                if let Some(t) = self.threads.get_mut(idx) {
                    t.next_input = "ok".to_owned();
                    t.state = ThreadState::Running {
                        kind,
                        steps: steps + 1,
                        quiet_required,
                        readers_share_required,
                    };
                }
            }
            ["cas", w_str, old_str, new_str] => {
                let w = w_str.parse::<usize>().unwrap_or(0);
                let old = old_str.parse::<u32>().unwrap_or(0);
                let new = new_str.parse::<u32>().unwrap_or(0);
                let seen = self.mem.get(w).copied().unwrap_or(0);
                if seen == old
                    && let Some(slot) = self.mem.get_mut(w)
                {
                    *slot = new;
                }
                if let Some(t) = self.threads.get_mut(idx) {
                    t.next_input = seen.to_string();
                    t.state = ThreadState::Running {
                        kind,
                        steps: steps + 1,
                        quiet_required,
                        readers_share_required,
                    };
                }
            }
            ["add", w_str, d_str] => {
                let w = w_str.parse::<usize>().unwrap_or(0);
                let d = d_str.parse::<u32>().unwrap_or(0);
                let seen = self.mem.get(w).copied().unwrap_or(0);
                if let Some(slot) = self.mem.get_mut(w) {
                    *slot = seen.wrapping_add(d);
                }
                if let Some(t) = self.threads.get_mut(idx) {
                    t.next_input = seen.to_string();
                    t.state = ThreadState::Running {
                        kind,
                        steps: steps + 1,
                        quiet_required,
                        readers_share_required,
                    };
                }
            }
            ["wait", w_str, v_str] => {
                let w = w_str.parse::<usize>().unwrap_or(0);
                let v = v_str.parse::<u32>().unwrap_or(0);
                if quiet_required {
                    self.violations.push("R6".to_owned());
                }
                if readers_share_required {
                    self.violations.push("R4".to_owned());
                }
                let cur = self.mem.get(w).copied().unwrap_or(0);
                if let Some(t) = self.threads.get_mut(idx) {
                    t.seen_wait_in_req = true;
                    if cur == v {
                        t.state = ThreadState::Sleeping {
                            kind,
                            word: w,
                            quiet_required,
                            readers_share_required,
                        };
                    } else {
                        t.next_input = "stale".to_owned();
                        t.state = ThreadState::Running {
                            kind,
                            steps: steps + 1,
                            quiet_required,
                            readers_share_required,
                        };
                    }
                }
            }
            ["wake", w_str, n_str] => {
                let w = w_str.parse::<usize>().unwrap_or(0);
                let mut n = n_str.parse::<u32>().unwrap_or(0);
                if quiet_required {
                    self.violations.push("R6".to_owned());
                }
                let mut woken = 0_u32;
                for t in &mut self.threads {
                    if n == 0 {
                        break;
                    }
                    if let ThreadState::Sleeping {
                        kind: sk,
                        word,
                        quiet_required: sq,
                        readers_share_required: sr,
                    } = t.state
                        && word == w
                    {
                        t.next_input = "woke".to_owned();
                        t.state = ThreadState::Running {
                            kind: sk,
                            steps: 0,
                            quiet_required: sq,
                            readers_share_required: sr,
                        };
                        woken += 1;
                        n -= 1;
                    }
                }
                if let Some(t) = self.threads.get_mut(idx) {
                    t.seen_wake_in_req = true;
                    t.next_input = woken.to_string();
                    t.state = ThreadState::Running {
                        kind,
                        steps: steps + 1,
                        quiet_required,
                        readers_share_required,
                    };
                }
            }
            ["done"] => {
                let mut blocked_violation = false;
                if let Some(t) = self.threads.get(idx)
                    && matches!(kind, ReqKind::Read | ReqKind::Write)
                {
                    for &b in &t.blocked_by {
                        if b {
                            blocked_violation = true;
                        }
                    }
                }
                if blocked_violation {
                    self.violations.push("R3".to_owned());
                }
                for other in &mut self.threads {
                    if let Some(slot) = other.blocked_by.get_mut(idx) {
                        *slot = false;
                    }
                }
                if let Some(t) = self.threads.get_mut(idx) {
                    if matches!(kind, ReqKind::Read | ReqKind::Write) {
                        t.holding = Some(kind);
                    }
                    t.blocked_by = [false; 6];
                    t.state = ThreadState::Idle;
                }
                self.check_r1();
            }
            ["gave_up"] => {
                if let Some(t) = self.threads.get_mut(idx) {
                    t.blocked_by = [false; 6];
                    t.state = ThreadState::Idle;
                }
            }
            _ => {
                self.violations.push("PROTOCOL".to_owned());
            }
        }
        self.check_r2();
    }

    fn spurious_wake(&mut self, idx: usize) {
        if let Some(t) = self.threads.get_mut(idx)
            && let ThreadState::Sleeping {
                kind,
                word: _,
                quiet_required,
                readers_share_required,
            } = t.state
        {
            t.next_input = "woke".to_owned();
            t.state = ThreadState::Running {
                kind,
                steps: 0,
                quiet_required,
                readers_share_required,
            };
        }
    }

    fn cancel_waiter(&mut self, idx: usize) {
        let was_sleeping = matches!(
            self.threads.get(idx).map(|t| t.state),
            Some(ThreadState::Sleeping { .. })
        );
        if !was_sleeping {
            return;
        }
        for other in &mut self.threads {
            if let Some(slot) = other.blocked_by.get_mut(idx) {
                *slot = false;
            }
        }
        if let Some(t) = self.threads.get_mut(idx)
            && let ThreadState::Sleeping {
                kind,
                word: _,
                quiet_required,
                readers_share_required,
            } = t.state
        {
            t.cancelled = true;
            t.next_input = "cancel".to_owned();
            t.state = ThreadState::Running {
                kind,
                steps: 0,
                quiet_required,
                readers_share_required,
            };
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Action {
    Start { tid: usize, kind: ReqKind },
    Step { tid: usize },
    SpuriousWake { tid: usize },
    Cancel { tid: usize },
}

fn action_strategy(n_threads: usize) -> impl Strategy<Value = Action> {
    let tid = 0..n_threads;
    let kind = prop_oneof![
        Just(ReqKind::Read),
        Just(ReqKind::Write),
        Just(ReqKind::Unlock)
    ];
    prop_oneof![
        4 => (tid.clone(), kind).prop_map(|(tid, kind)| Action::Start { tid, kind }),
        10 => tid.clone().prop_map(|tid| Action::Step { tid }),
        1 => tid.clone().prop_map(|tid| Action::SpuriousWake { tid }),
        1 => tid.prop_map(|tid| Action::Cancel { tid }),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn random_schedules_respect_all_rules(
        n_threads in 2..=6_usize,
        actions in prop::collection::vec(action_strategy(6), 0..200)
    ) {
        let mut world = World::new(n_threads);
        for action in actions {
            match action {
                Action::Start { tid, kind } => world.start_request(tid % n_threads, kind),
                Action::Step { tid } => world.step_thread(tid % n_threads),
                Action::SpuriousWake { tid } => world.spurious_wake(tid % n_threads),
                Action::Cancel { tid } => world.cancel_waiter(tid % n_threads),
            }
            prop_assert!(
                world.violations.is_empty(),
                "violations: {:?}",
                world.violations
            );
        }
    }
}

#[test]
fn check_r1_catches_two_writers() {
    let mut world = World::new(2);
    if let Some(t) = world.threads.get_mut(0) {
        t.holding = Some(ReqKind::Write);
    }
    if let Some(t) = world.threads.get_mut(1) {
        t.holding = Some(ReqKind::Write);
    }
    world.check_r1();
    assert!(world.violations.contains(&"R1".to_owned()));
}

#[test]
fn check_r2_catches_sleeper_with_no_holder() {
    let mut world = World::new(1);
    if let Some(t) = world.threads.get_mut(0) {
        t.state = ThreadState::Sleeping {
            kind: ReqKind::Read,
            word: 1,
            quiet_required: false,
            readers_share_required: false,
        };
    }
    world.check_r2();
    assert!(world.violations.contains(&"R2".to_owned()));
}
