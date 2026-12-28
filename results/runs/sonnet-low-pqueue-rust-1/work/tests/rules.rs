mod world;

use proptest::prelude::*;
use proptest::test_runner::TestRunner;
use solution::Machine;
use world::drive::{Bounds, acts, explore, play};
use world::mutants::{BlindWrite, Boastful, Locked, NoSave, NoSaveOfPredecessor, SaveHappy};
use world::{Program, Violation};

fn random<P: Program>(crash_weight: u32) -> Result<(), String> {
    let mut runner = TestRunner::new(ProptestConfig {
        cases: 1000,
        failure_persistence: None,
        ..ProptestConfig::default()
    });
    runner
        .run(&acts(crash_weight), |(n, acts)| {
            let result = play::<P>(n, &acts).map(|_| ());
            prop_assert_eq!(result, Ok(()));
            Ok(())
        })
        .map_err(|e| e.to_string())
}

fn exhaust<P: Program>(requests: &'static [u32], crashes: u32) -> Result<(), Violation> {
    let states = explore::<P>(Bounds { requests, crashes })?;
    println!("{requests:?} requests, {crashes} crashes: {states} states");
    Ok(())
}

fn caught<P: Program>(requests: &'static [u32], crashes: u32, rule: Violation) {
    assert_eq!(exhaust::<P>(requests, crashes), Err(rule));
}

fn caught_at_random<P: Program>(crash_weight: u32, rule: Violation) {
    let message = random::<P>(crash_weight).unwrap_err();
    assert!(message.contains(&format!("{rule:?}")), "{message}");
}

#[test]
fn r1_exhaustive_without_crashes() {
    assert_eq!(exhaust::<Machine>(&[2, 2], 0), Ok(()));
    assert_eq!(exhaust::<Machine>(&[1, 1, 1], 0), Ok(()));
}

#[test]
fn r2_r3_exhaustive_with_crashes() {
    assert_eq!(exhaust::<Machine>(&[3], 3), Ok(()));
    assert_eq!(exhaust::<Machine>(&[2, 2], 2), Ok(()));
    assert_eq!(exhaust::<Machine>(&[1, 1, 1], 1), Ok(()));
}

#[test]
fn r1_random() {
    assert_eq!(random::<Machine>(0), Ok(()));
}

#[test]
fn r2_random_crashes() {
    assert_eq!(random::<Machine>(1), Ok(()));
}

#[test]
fn r3_random_frequent_crashes() {
    assert_eq!(random::<Machine>(8), Ok(()));
}

#[test]
fn r4_r5_full_log_alone() {
    use world::{Op, World};
    let mut world: World<Machine> = World::new(4, false);
    for t in 0..4 {
        world.start(t);
        world.solo(t).unwrap();
        while !world.step(t).unwrap() {}
        for i in 0..40 {
            world.request(t, Op::Put(1_000_000 - i));
            world.solo(t).unwrap();
            while !world.step(t).unwrap() {}
        }
    }
    world.crash(|_, c| c[0]);
    world.start(3);
    world.solo(3).unwrap();
}

#[test]
fn r1_catches_a_blind_write() {
    caught::<BlindWrite>(&[2, 1], 0, Violation::NotAQueue);
    caught_at_random::<BlindWrite>(0, Violation::NotAQueue);
}

#[test]
fn r2_catches_missing_saves() {
    caught::<NoSave>(&[1], 1, Violation::Lost);
    caught_at_random::<NoSave>(1, Violation::Lost);
}

#[test]
fn r2_catches_an_unsaved_predecessor() {
    caught::<NoSaveOfPredecessor>(&[2, 2], 2, Violation::Lost);
}

#[test]
fn r3_catches_a_boastful_restart() {
    caught::<Boastful>(&[1], 1, Violation::DishonestRestart);
    caught_at_random::<Boastful>(8, Violation::DishonestRestart);
}

#[test]
fn r4_catches_a_lock() {
    caught::<Locked>(&[1, 1], 0, Violation::Blocked);
    caught_at_random::<Locked>(0, Violation::Blocked);
}

#[test]
fn r5_catches_extra_saves() {
    caught::<SaveHappy>(&[1], 0, Violation::TooManySaves);
    caught_at_random::<SaveHappy>(0, Violation::TooManySaves);
}
