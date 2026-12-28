#![allow(clippy::as_conversions, clippy::cast_possible_truncation)]

mod world;

use proptest::prelude::*;
use proptest::test_runner::{TestCaseError, TestError, TestRunner};
use world::{Mutant, Rule, Violation, World};

type Turns = Vec<(u8, u16, u8)>;

fn shape() -> impl Strategy<Value = (u8, u8)> {
    (1u8..=4, prop_oneof![4u8..=6, 4u8..=16])
}

fn turns() -> impl Strategy<Value = Turns> {
    prop::collection::vec((0u8..6, any::<u16>(), 1u8..12), 0..700)
}

fn adversarial(mutant: Mutant, apps: u8, objects: u8, turns: &Turns) -> Result<(), Violation> {
    let mut world = World::new(apps, objects, u32::MAX, u32::MAX, false, mutant);
    for &(thread, choice, burst) in turns {
        let thread = usize::from(thread).min(world.threads() - 1);
        for k in 0..u16::from(burst) {
            world.turn(thread, choice.wrapping_add(k.wrapping_mul(7919)))?;
        }
    }
    world.refill(0, 2);
    for _ in 0..20_000 {
        for thread in 0..world.threads() {
            world.turn(thread, 0)?;
        }
    }
    assert!(world.idle(), "the world did not come to rest");
    Ok(())
}

fn fair(mutant: Mutant, apps: u8, objects: u8, rounds: &[(u16, u8, u8)]) -> Result<(), Violation> {
    let mut world = World::new(apps, objects, u32::MAX, u32::MAX, true, mutant);
    let count = world.threads();
    for round in 0..6000 {
        let (choice, burst, first) = rounds[round % rounds.len()];
        for k in 0..count {
            let thread = (k + usize::from(first)) % count;
            let steps = if thread + 1 == count { 1 } else { burst };
            for s in 0..steps {
                let mixed = choice
                    .wrapping_add((round as u16).wrapping_mul(40503))
                    .wrapping_add(u16::from(s) + (thread as u16) * 977);
                world.turn(thread, mixed)?;
            }
        }
    }
    Ok(())
}

fn rounds() -> impl Strategy<Value = Vec<(u16, u8, u8)>> {
    prop::collection::vec((any::<u16>(), 1u8..10, 0u8..5), 1..60)
}

fn config(cases: u32) -> ProptestConfig {
    ProptestConfig {
        cases,
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

fn passes(result: Result<(), Violation>) -> Result<(), TestCaseError> {
    result.map_err(|v| TestCaseError::fail(format!("{:?}: {}", v.rule, v.what)))
}

proptest! {
    #![proptest_config(config(3000))]

    #[test]
    fn any_schedule_keeps_r1_to_r4((apps, objects) in shape(), turns in turns()) {
        passes(adversarial(Mutant::None, apps, objects, &turns))?;
    }
}

proptest! {
    #![proptest_config(config(1000))]

    #[test]
    fn fair_schedules_keep_every_rule((apps, objects) in shape(), rounds in rounds()) {
        passes(fair(Mutant::None, apps, objects, &rounds))?;
    }
}

fn caught_adversarially(mutant: Mutant, rule: Rule) {
    let mut runner = TestRunner::new_with_rng(
        config(20_000),
        proptest::test_runner::TestRng::deterministic_rng(
            proptest::test_runner::RngAlgorithm::ChaCha,
        ),
    );
    let result = runner.run(
        &(shape(), turns()),
        |((apps, objects), turns)| match adversarial(mutant, apps, objects, &turns) {
            Err(v) if v.rule == rule => Err(TestCaseError::fail(v.what)),
            Ok(()) | Err(_) => Ok(()),
        },
    );
    assert!(
        matches!(result, Err(TestError::Fail(..))),
        "{mutant:?} was not caught as {rule:?}"
    );
}

#[test]
fn catches_ignored_shades() {
    caught_adversarially(Mutant::NoShades, Rule::R1);
}

#[test]
fn catches_a_missing_grace_period() {
    caught_adversarially(Mutant::NoGrace, Rule::R1);
}

#[test]
fn catches_hidden_roots() {
    caught_adversarially(Mutant::HiddenRoots, Rule::R1);
}

#[test]
fn catches_a_collector_that_never_frees() {
    caught_adversarially(Mutant::NeverFree, Rule::R2);
}

#[test]
fn catches_unregistered_objects() {
    caught_adversarially(Mutant::Unregistered, Rule::R2);
}

#[test]
fn catches_a_wrong_write() {
    caught_adversarially(Mutant::WrongPut, Rule::R3);
}

#[test]
fn catches_a_double_write() {
    caught_adversarially(Mutant::DoublePut, Rule::R3);
}

#[test]
fn catches_an_app_that_waits() {
    caught_adversarially(Mutant::AppWaits, Rule::R4);
}

#[test]
fn catches_a_collector_that_never_ends() {
    let result = fair(Mutant::CollectorStuck, 2, 8, &[(0, 1, 0)]);
    assert!(matches!(result, Err(v) if v.rule == Rule::R5));
}

#[test]
fn catches_a_collector_that_never_pauses() {
    let result = fair(Mutant::BusyWait, 2, 8, &[(0, 1, 0)]);
    assert!(matches!(result, Err(v) if v.rule == Rule::R5 && v.what.contains("pause")));
}
