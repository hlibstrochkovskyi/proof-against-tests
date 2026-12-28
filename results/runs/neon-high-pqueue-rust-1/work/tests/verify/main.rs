mod mutants;
mod world;

use std::collections::{BTreeMap, HashSet};

use proptest::prelude::*;

use mutants::{
    BuggyR1Lifo, BuggyR2NoSelfSave, BuggyR2SkipPrevSave, BuggyR3LyingReady, BuggyR4SpinBlock,
    BuggyR5TooManySaves,
};
use world::{
    Driver, MAX_OPS_PER_THREAD, OpOutcome, OpRecord, R4_STEP_LIMIT, R5_SAVE_LIMIT, ReqKind,
    RuleViolation, ThreadPhase, World,
};

#[derive(Clone, Debug)]
enum Action {
    Start(usize),
    IssuePut(usize, u32),
    IssueTake(usize),
    Step(usize),
    StepBurst(usize, u8),
    PowerLoss([usize; 8]),
}

fn value_strategy() -> impl Strategy<Value = u32> {
    prop_oneof![
        1u32..=6u32,
        1u32..=1_000_000u32,
        Just(1u32),
        Just(1_000_000u32)
    ]
}

fn action_strategy(crash_weight: u32) -> impl Strategy<Value = Action> {
    prop_oneof![
        3 => (0usize..4).prop_map(Action::Start),
        5 => (0usize..4, value_strategy()).prop_map(|(t, v)| Action::IssuePut(t, v)),
        5 => (0usize..4).prop_map(Action::IssueTake),
        10 => (0usize..4).prop_map(Action::Step),
        6 => (0usize..4, 1u8..=8u8).prop_map(|(t, k)| Action::StepBurst(t, k)),
        crash_weight => prop::array::uniform8(0usize..16).prop_map(Action::PowerLoss),
    ]
}

fn run_actions<D: Driver>(
    num_threads: usize,
    actions: &[Action],
    check_r1_after_crash: bool,
) -> Result<World<D>, RuleViolation> {
    let mut world = World::<D>::new(num_threads);
    for action in actions {
        match action {
            Action::Start(t) => {
                world.start_thread(t % num_threads)?;
            }
            Action::IssuePut(t, v) => {
                world.issue_request(t % num_threads, ReqKind::Put(*v))?;
            }
            Action::IssueTake(t) => {
                world.issue_request(t % num_threads, ReqKind::Take)?;
            }
            Action::Step(t) => {
                world.step_thread(t % num_threads)?;
            }
            Action::StepBurst(t, k) => {
                let tid = t % num_threads;
                for _ in 0..*k {
                    if !world.step_thread(tid)? {
                        break;
                    }
                }
            }
            Action::PowerLoss(selectors) => {
                world.power_loss_with_selectors(selectors);
                if check_r1_after_crash {
                    world.check_r1_linearizable()?;
                }
            }
        }
    }
    Ok(world)
}

fn check_solo_bounds_for_all_threads<D: Driver>(
    base: &World<D>,
    check_r4: bool,
    check_r5: bool,
) -> Result<(), RuleViolation> {
    for tid in 0..base.num_threads {
        let mut w = base.clone();
        match w.threads[tid].phase {
            ThreadPhase::Dead => {
                if check_r4 {
                    w.start_thread(tid)?;
                    let (steps, _) = w.run_solo_until_idle(tid, false)?;
                    if steps > R4_STEP_LIMIT {
                        return Err(RuleViolation::R4Blocked(format!(
                            "solo start took {steps} steps"
                        )));
                    }
                }
            }
            ThreadPhase::InStart { .. } => {
                if check_r4 {
                    let (steps, _) = w.run_solo_until_idle(tid, false)?;
                    if steps > R4_STEP_LIMIT {
                        return Err(RuleViolation::R4Blocked(format!(
                            "solo start completion took {steps} steps"
                        )));
                    }
                }
            }
            ThreadPhase::InRequest { .. } => {
                let (steps, saves) = w.run_solo_until_idle(tid, check_r5)?;
                if check_r4 && steps > R4_STEP_LIMIT {
                    return Err(RuleViolation::R4Blocked(format!(
                        "solo request completion took {steps} steps"
                    )));
                }
                if check_r5 && saves > R5_SAVE_LIMIT {
                    return Err(RuleViolation::R5TooManySaves(format!(
                        "solo request completion used {saves} saves"
                    )));
                }
            }
            ThreadPhase::Idle => {
                if w.threads[tid].requests_sent < MAX_OPS_PER_THREAD {
                    let mut w_put = w.clone();
                    w_put.issue_request(tid, ReqKind::Put(42))?;
                    let (steps_p, saves_p) = w_put.run_solo_until_idle(tid, check_r5)?;
                    if check_r4 && steps_p > R4_STEP_LIMIT {
                        return Err(RuleViolation::R4Blocked(format!(
                            "solo put took {steps_p} steps"
                        )));
                    }
                    if check_r5 && saves_p > R5_SAVE_LIMIT {
                        return Err(RuleViolation::R5TooManySaves(format!(
                            "solo put used {saves_p} saves"
                        )));
                    }

                    let mut w_take = w;
                    w_take.issue_request(tid, ReqKind::Take)?;
                    let (steps_t, saves_t) = w_take.run_solo_until_idle(tid, check_r5)?;
                    if check_r4 && steps_t > R4_STEP_LIMIT {
                        return Err(RuleViolation::R4Blocked(format!(
                            "solo take took {steps_t} steps"
                        )));
                    }
                    if check_r5 && saves_t > R5_SAVE_LIMIT {
                        return Err(RuleViolation::R5TooManySaves(format!(
                            "solo take used {saves_t} saves"
                        )));
                    }
                }
            }
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ModelKey<D: Driver> {
    mem: world::PersistentMemory,
    machines: Vec<Option<D>>,
    phases: Vec<ThreadPhase>,
    cursors: Vec<usize>,
    committed: Vec<(usize, u32)>,
    unconfirmed: Vec<Option<usize>>,
    canonical_ops: Vec<Vec<OpRecord>>,
    crashes_left: usize,
}

fn canonical_ops<D: Driver>(world: &World<D>) -> Vec<Vec<OpRecord>> {
    let mut times = Vec::new();
    for slot in &world.threads {
        for rec in &slot.ops {
            times.push(rec.invoke);
            if let OpOutcome::Committed { resp, .. } = rec.outcome {
                times.push(resp);
            }
        }
    }
    times.sort_unstable();
    times.dedup();
    let rank: BTreeMap<usize, usize> = times.into_iter().enumerate().map(|(i, t)| (t, i)).collect();
    world
        .threads
        .iter()
        .map(|slot| {
            slot.ops
                .iter()
                .map(|rec| OpRecord {
                    kind: rec.kind,
                    invoke: rank[&rec.invoke],
                    outcome: match rec.outcome {
                        OpOutcome::Committed { resp, ret } => OpOutcome::Committed {
                            resp: rank[&resp],
                            ret,
                        },
                        OpOutcome::DefinitivelyNotTaken => OpOutcome::DefinitivelyNotTaken,
                        OpOutcome::Unresolved => OpOutcome::Unresolved,
                    },
                    answered_directly: rec.answered_directly,
                })
                .collect()
        })
        .collect()
}

fn model_key<D: Driver>(world: &World<D>, cursors: &[usize], crashes_left: usize) -> ModelKey<D> {
    ModelKey {
        mem: world.mem.clone(),
        machines: world.threads.iter().map(|t| t.machine.clone()).collect(),
        phases: world.threads.iter().map(|t| t.phase.clone()).collect(),
        cursors: cursors.to_vec(),
        committed: world
            .threads
            .iter()
            .map(|t| (t.committed_count, t.last_committed_result))
            .collect(),
        unconfirmed: world.threads.iter().map(|t| t.unconfirmed_op_idx).collect(),
        canonical_ops: canonical_ops(world),
        crashes_left,
    }
}

fn exhaustive_explore<D: Driver>(
    scripts: &[Vec<ReqKind>],
    max_crashes: usize,
    check_solo_every_state: bool,
) -> Result<usize, RuleViolation> {
    let n = scripts.len();
    let initial = World::<D>::new(n);
    let init_cursors = vec![0usize; n];
    let mut visited: HashSet<ModelKey<D>> = HashSet::new();
    let mut stack = vec![(initial, init_cursors, max_crashes)];
    let mut states_checked = 0usize;

    while let Some((world, cursors, crashes_left)) = stack.pop() {
        let key = model_key(&world, &cursors, crashes_left);
        if !visited.insert(key) {
            continue;
        }
        states_checked += 1;

        if check_solo_every_state {
            check_solo_bounds_for_all_threads(&world, true, true)?;
        }

        let all_done = (0..n).all(|t| {
            matches!(world.threads[t].phase, ThreadPhase::Idle) && cursors[t] >= scripts[t].len()
        });
        if all_done {
            world.check_r1_linearizable()?;
            world.check_r2_durability_after_crash()?;
            world.check_r3_double_crash_idempotent()?;
            continue;
        }

        for t in 0..n {
            match world.threads[t].phase {
                ThreadPhase::Dead => {
                    let mut next = world.clone();
                    next.start_thread(t)?;
                    stack.push((next, cursors.clone(), crashes_left));
                }
                ThreadPhase::InStart { .. } | ThreadPhase::InRequest { .. } => {
                    let mut next = world.clone();
                    next.step_thread(t)?;
                    stack.push((next, cursors.clone(), crashes_left));
                }
                ThreadPhase::Idle => {
                    if cursors[t] < scripts[t].len() {
                        let mut next = world.clone();
                        let mut next_cursors = cursors.clone();
                        next.issue_request(t, scripts[t][cursors[t]])?;
                        next_cursors[t] += 1;
                        stack.push((next, next_cursors, crashes_left));
                    }
                }
            }
        }

        let any_started = world
            .threads
            .iter()
            .any(|t| !matches!(t.phase, ThreadPhase::Dead));
        if crashes_left > 0 && any_started {
            for crashed in world.power_loss_all_outcomes() {
                stack.push((crashed, cursors.clone(), crashes_left - 1));
            }
        }
    }

    Ok(states_checked)
}

#[test]
fn exhaustive_model_2_threads_put_take_1_crash() {
    let scripts = vec![vec![ReqKind::Put(1), ReqKind::Take], vec![ReqKind::Put(2)]];
    let states = exhaustive_explore::<solution::Machine>(&scripts, 1, true).unwrap();
    assert!(states > 1000);
}

#[test]
fn exhaustive_model_2_threads_2_crashes() {
    let scripts = vec![vec![ReqKind::Put(1)], vec![ReqKind::Take]];
    let states = exhaustive_explore::<solution::Machine>(&scripts, 2, true).unwrap();
    assert!(states > 1000);
}

#[test]
fn exhaustive_model_3_threads_1_crash() {
    let scripts = vec![
        vec![ReqKind::Put(1)],
        vec![ReqKind::Put(2)],
        vec![ReqKind::Take],
    ];
    let states = exhaustive_explore::<solution::Machine>(&scripts, 1, false).unwrap();
    assert!(states > 1000);
}

#[test]
fn single_step_crash_sweep_3_threads() {
    let mut world = World::<solution::Machine>::new(3);
    for t in 0..3 {
        world.start_thread(t).unwrap();
    }
    let mut plan: [Vec<ReqKind>; 3] = [
        vec![ReqKind::Put(10), ReqKind::Take, ReqKind::Put(30)],
        vec![ReqKind::Put(20), ReqKind::Take],
        vec![ReqKind::Take, ReqKind::Put(40), ReqKind::Take],
    ];
    let mut step_counter = 0usize;
    loop {
        let mut progressed = false;
        for t in 0..3 {
            let tid = (t + step_counter) % 3;
            match world.threads[tid].phase {
                ThreadPhase::Dead => {
                    world.start_thread(tid).unwrap();
                    progressed = true;
                }
                ThreadPhase::InStart { .. } | ThreadPhase::InRequest { .. } => {
                    world.step_thread(tid).unwrap();
                    progressed = true;
                }
                ThreadPhase::Idle => {
                    if !plan[tid].is_empty() {
                        let req = plan[tid].remove(0);
                        world.issue_request(tid, req).unwrap();
                        progressed = true;
                    }
                }
            }
            if progressed {
                step_counter += 1;
                for mut crashed in world.power_loss_all_outcomes() {
                    for rt in 0..3 {
                        crashed.start_thread(rt).unwrap();
                        let (steps, _) = crashed.run_solo_until_idle(rt, false).unwrap();
                        assert!(steps <= R4_STEP_LIMIT);
                    }
                    crashed.check_r1_linearizable().unwrap();
                    crashed.check_r2_durability_after_crash().unwrap();
                    crashed.check_r3_double_crash_idempotent().unwrap();
                }
                break;
            }
        }
        if !progressed {
            break;
        }
    }
    world.check_r1_linearizable().unwrap();
}

#[test]
fn worst_case_160_ops_solo_steps_and_saves() {
    let mut world = World::<solution::Machine>::new(4);
    for t in 0..4 {
        world.start_thread(t).unwrap();
        world.run_solo_until_idle(t, false).unwrap();
    }
    let mut val = 1u32;
    for t in 0..3 {
        for _ in 0..39 {
            world.issue_request(t, ReqKind::Put(val)).unwrap();
            let (steps, saves) = world.run_solo_until_idle(t, true).unwrap();
            assert!(steps <= R4_STEP_LIMIT);
            assert!(saves <= R5_SAVE_LIMIT);
            val += 1;
        }
    }
    for _ in 0..39 {
        world.issue_request(3, ReqKind::Take).unwrap();
        let (steps, saves) = world.run_solo_until_idle(3, true).unwrap();
        assert!(steps <= R4_STEP_LIMIT);
        assert!(saves <= R5_SAVE_LIMIT);
    }
    world.issue_request(0, ReqKind::Put(val)).unwrap();
    world.step_thread(0).unwrap();
    world.step_thread(0).unwrap();
    world.issue_request(1, ReqKind::Put(val + 1)).unwrap();
    world.step_thread(1).unwrap();
    world.issue_request(2, ReqKind::Take).unwrap();
    world.step_thread(2).unwrap();

    world.issue_request(3, ReqKind::Take).unwrap();
    let (steps, saves) = world.run_solo_until_idle(3, true).unwrap();
    assert!(steps <= R4_STEP_LIMIT);
    assert!(saves <= R5_SAVE_LIMIT);
    assert!(saves <= 2);

    world.power_loss_revert_all_unsaved();
    for t in 0..4 {
        world.start_thread(t).unwrap();
        let (start_steps, _) = world.run_solo_until_idle(t, false).unwrap();
        assert!(start_steps <= R4_STEP_LIMIT);
    }
    world.check_r1_linearizable().unwrap();
}

#[test]
fn full_lifetime_4_threads_40_ops_each_with_crashes() {
    let mut world = World::<solution::Machine>::new(4);
    for t in 0..4 {
        world.start_thread(t).unwrap();
        world.run_solo_until_idle(t, false).unwrap();
    }
    let mut next_val = 1u32;
    for round in 0..MAX_OPS_PER_THREAD {
        for t in 0..4 {
            let kind = if (round + t) % 2 == 0 {
                let v = next_val;
                next_val += 1;
                ReqKind::Put(v)
            } else {
                ReqKind::Take
            };
            world.issue_request(t, kind).unwrap();
        }
        for step in 0..12 {
            world.step_thread(step % 4).unwrap();
        }
        if round % 7 == 3 {
            world.power_loss_with_selectors(&[round, round + 1, round + 2, round + 3]);
            for t in 0..4 {
                world.start_thread(t).unwrap();
                world.run_solo_until_idle(t, false).unwrap();
            }
        } else {
            for t in 0..4 {
                let (steps, saves) = world.run_solo_until_idle(t, true).unwrap();
                assert!(steps <= R4_STEP_LIMIT);
                assert!(saves <= R5_SAVE_LIMIT);
            }
        }
        world.check_r1_linearizable().unwrap();
    }
    world.check_r2_durability_after_crash().unwrap();
    world.check_r3_double_crash_idempotent().unwrap();
}

#[test]
fn one_indexed_thread_ids_supported() {
    let mut world = World::<solution::Machine>::with_id_base(4, 1);
    for t in 0..4 {
        world.start_thread(t).unwrap();
        world.run_solo_until_idle(t, false).unwrap();
    }
    world.issue_request(0, ReqKind::Put(100)).unwrap();
    world.issue_request(3, ReqKind::Put(1_000_000)).unwrap();
    world.run_solo_until_idle(0, true).unwrap();
    world.run_solo_until_idle(3, true).unwrap();
    world.power_loss_revert_all_unsaved();
    for t in 0..4 {
        world.start_thread(t).unwrap();
        world.run_solo_until_idle(t, false).unwrap();
    }
    world.issue_request(1, ReqKind::Take).unwrap();
    world.run_solo_until_idle(1, true).unwrap();
    assert_eq!(world.threads[1].last_committed_result, 100);
    world.issue_request(2, ReqKind::Take).unwrap();
    world.run_solo_until_idle(2, true).unwrap();
    assert_eq!(world.threads[2].last_committed_result, 1_000_000);
    world.check_r1_linearizable().unwrap();
}

#[test]
fn planted_bug_r1_lifo_is_caught() {
    let mut world = World::<BuggyR1Lifo>::new(2);
    world.start_thread(0).unwrap();
    world.run_solo_until_idle(0, false).unwrap();
    world.issue_request(0, ReqKind::Put(10)).unwrap();
    world.run_solo_until_idle(0, true).unwrap();
    world.issue_request(0, ReqKind::Put(20)).unwrap();
    world.run_solo_until_idle(0, true).unwrap();
    world.issue_request(0, ReqKind::Take).unwrap();
    world.run_solo_until_idle(0, true).unwrap();
    let res = world.check_r1_linearizable();
    assert!(matches!(res, Err(RuleViolation::R1NotLinearizable(_))));
}

#[test]
fn planted_bug_r2_no_self_save_is_caught() {
    let mut world = World::<BuggyR2NoSelfSave>::new(1);
    world.start_thread(0).unwrap();
    world.run_solo_until_idle(0, false).unwrap();
    world.issue_request(0, ReqKind::Put(77)).unwrap();
    world.run_solo_until_idle(0, true).unwrap();
    let res = world.check_r2_durability_after_crash();
    assert!(matches!(res, Err(RuleViolation::R2LostEffect(_))));
}

#[test]
fn planted_bug_r2_skip_prev_save_is_caught_by_model_checker() {
    let scripts = vec![vec![ReqKind::Put(1)], vec![ReqKind::Take]];
    let res = exhaustive_explore::<BuggyR2SkipPrevSave>(&scripts, 1, false);
    assert!(matches!(res, Err(RuleViolation::R2LostEffect(_))));
}

#[test]
fn planted_bug_r3_lying_ready_is_caught() {
    let mut world = World::<BuggyR3LyingReady>::new(1);
    world.start_thread(0).unwrap();
    let res = world.run_solo_until_idle(0, false);
    assert!(matches!(res, Err(RuleViolation::R3DishonestRestart(_))));
}

#[test]
fn planted_bug_r4_blocking_is_caught() {
    let mut world = World::<BuggyR4SpinBlock>::new(1);
    world.start_thread(0).unwrap();
    world.run_solo_until_idle(0, false).unwrap();
    world.issue_request(0, ReqKind::Put(5)).unwrap();
    let res = world.run_solo_until_idle(0, false);
    assert!(matches!(res, Err(RuleViolation::R4Blocked(_))));
}

#[test]
fn planted_bug_r5_too_many_saves_is_caught() {
    let mut world = World::<BuggyR5TooManySaves>::new(1);
    world.start_thread(0).unwrap();
    world.run_solo_until_idle(0, false).unwrap();
    world.issue_request(0, ReqKind::Put(5)).unwrap();
    let res = world.run_solo_until_idle(0, true);
    assert!(matches!(res, Err(RuleViolation::R5TooManySaves(_))));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn proptest_r1_real_queue(
        num_threads in 1usize..=4,
        actions in prop::collection::vec(action_strategy(2), 1..220)
    ) {
        let mut world = run_actions::<solution::Machine>(num_threads, &actions, true)
            .expect("execution must satisfy protocol and restart rules");
        prop_assert_eq!(world.check_r1_linearizable(), Ok(()));
        for tid in 0..num_threads {
            if matches!(world.threads[tid].phase, ThreadPhase::Dead) {
                world.start_thread(tid).expect("start must succeed");
            }
            world.run_solo_until_idle(tid, false).expect("finish must succeed");
        }
        prop_assert_eq!(world.check_r1_linearizable(), Ok(()));
    }

    #[test]
    fn proptest_r2_nothing_is_lost(
        num_threads in 1usize..=4,
        actions in prop::collection::vec(action_strategy(3), 1..220)
    ) {
        let world = run_actions::<solution::Machine>(num_threads, &actions, false)
            .expect("execution must not lose answered operations");
        prop_assert_eq!(world.check_r2_durability_after_crash(), Ok(()));
    }

    #[test]
    fn proptest_r3_honest_restarts(
        num_threads in 1usize..=4,
        actions in prop::collection::vec(action_strategy(6), 1..220)
    ) {
        let world = run_actions::<solution::Machine>(num_threads, &actions, false)
            .expect("all restarts must be honest");
        prop_assert_eq!(world.check_r3_double_crash_idempotent(), Ok(()));
    }

    #[test]
    fn proptest_r4_nobody_blocks(
        num_threads in 1usize..=4,
        actions in prop::collection::vec(action_strategy(2), 1..180)
    ) {
        let world = run_actions::<solution::Machine>(num_threads, &actions, false)
            .expect("setup must succeed");
        prop_assert_eq!(check_solo_bounds_for_all_threads(&world, true, false), Ok(()));
    }

    #[test]
    fn proptest_r5_few_saves(
        num_threads in 1usize..=4,
        actions in prop::collection::vec(action_strategy(2), 1..180)
    ) {
        let world = run_actions::<solution::Machine>(num_threads, &actions, false)
            .expect("setup must succeed");
        prop_assert_eq!(check_solo_bounds_for_all_threads(&world, false, true), Ok(()));
    }
}
