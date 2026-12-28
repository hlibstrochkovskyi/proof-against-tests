use crate::world::{Broken, COLLECT_LIMIT, Drops, Fault, Move, Request, Rule, World};
use proptest::prelude::*;
use solution::Patience;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

#[derive(Clone, Copy, Debug)]
struct Burst {
    thread: u8,
    length: u8,
    pick: u16,
}

#[derive(Clone, Copy, Debug)]
enum Turns {
    EveryStep,
    OnlyOnPause,
}

fn choose(world: &World, thread: usize, pick: usize) -> Move {
    if world.is_taking(thread) {
        let free = world.free_objects();
        return Move::Take(thread, free[pick % free.len()]);
    }
    if !world.is_idle(thread) {
        return Move::Step(thread);
    }
    if thread == world.collector() {
        return Move::Begin(thread, Request::Collect);
    }
    let mut kinds = world.requests(thread, 2);
    kinds.push(vec![Request::Rest]);
    let kind = &kinds[pick % kinds.len()];
    Move::Begin(thread, kind[(pick / 8) % kind.len()])
}

fn scramble(pick: u16, step: usize) -> usize {
    (usize::from(pick) + step).wrapping_mul(40_503) % 65_537
}

fn chaos(
    apps: usize,
    objects: usize,
    patience: Patience,
    bursts: &[Burst],
    fault: Fault,
) -> Result<u32, Broken> {
    let mut world = World::new(apps, objects, patience, Drops::KeepUntilDone, fault);
    for burst in bursts {
        let thread = usize::from(burst.thread) % (apps + 2);
        let thread = thread.min(apps);
        for step in 0..usize::from(burst.length) {
            let action = choose(&world, thread, scramble(burst.pick, step));
            world.act(action)?;
        }
    }
    for thread in 0..=apps {
        world.finish(thread)?;
    }
    for _ in 0..2 {
        world.run(apps, Request::Collect)?;
    }
    Ok(world.collects)
}

fn fair(
    apps: usize,
    objects: usize,
    picks: &[u16],
    turns: Turns,
    fault: Fault,
) -> Result<u32, Broken> {
    let mut world = World::new(apps, objects, Patience::USUAL, Drops::LoseAtOnce, fault);
    let mut worst = 0;
    let mut turn = 0;
    while world.collects < 6 {
        let others_run = match turns {
            Turns::EveryStep => true,
            Turns::OnlyOnPause => world.wants_pause() || world.is_idle(apps),
        };
        world.act(choose(&world, apps, 0))?;
        worst = worst.max(world.collect_steps);
        if worst > COLLECT_LIMIT {
            return Err(Broken {
                rule: Rule::R5,
                what: "collect takes too long".to_owned(),
            });
        }
        if others_run {
            for thread in 0..apps {
                turn += 1;
                let pick = scramble(picks[turn % picks.len()], turn);
                world.act(choose(&world, thread, pick))?;
            }
        }
    }
    Ok(worst)
}

fn bursts() -> impl Strategy<Value = Vec<Burst>> {
    let length = prop_oneof![1_u8..4, 1_u8..12, 1_u8..90];
    let burst = (any::<u8>(), length, any::<u16>()).prop_map(|(thread, length, pick)| Burst {
        thread,
        length,
        pick,
    });
    prop::collection::vec(burst, 0..600)
}

fn turns() -> impl Strategy<Value = Turns> {
    prop_oneof![Just(Turns::EveryStep), Just(Turns::OnlyOnPause)]
}

fn patience() -> impl Strategy<Value = Patience> {
    prop_oneof![4 => (0_u16..8).prop_map(Patience), 1 => Just(Patience::USUAL)]
}

fn cases() -> u32 {
    std::env::var("CASES").map_or(4000, |cases| cases.parse().unwrap())
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: cases(),
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn chaos_breaks_no_rule(apps in 1_usize..=4, objects in 4_usize..=16, patience in patience(), bursts in bursts()) {
        let outcome = chaos(apps, objects, patience, &bursts, Fault::None);
        prop_assert!(outcome.is_ok(), "{outcome:?}");
    }

    #[test]
    fn fair_collections_end(
        apps in 1_usize..=4,
        objects in 4_usize..=16,
        picks in prop::collection::vec(any::<u16>(), 1..200),
        turns in turns(),
    ) {
        let outcome = fair(apps, objects, &picks, turns, Fault::None);
        prop_assert!(outcome.is_ok(), "{outcome:?}");
    }
}

#[test]
fn an_endless_wait_is_caught() {
    for turns in [Turns::EveryStep, Turns::OnlyOnPause] {
        let outcome = fair(2, 4, &[1, 2, 3], turns, Fault::CollectorWaitsForever);
        assert_eq!(outcome.unwrap_err().rule, Rule::R5);
    }
}

#[test]
fn chaos_catches_planted_bugs() {
    use proptest::strategy::ValueTree;
    use proptest::test_runner::TestRunner;
    for (fault, rule) in [
        (Fault::LosesShades, Rule::R1),
        (Fault::LosesHolds, Rule::R1),
        (Fault::HandshakeSeesNobody, Rule::R1),
        (Fault::ForgetsToUnlist, Rule::R1),
        (Fault::NeverStopsHolding, Rule::R2),
        (Fault::ReadsWrongValue, Rule::R3),
        (Fault::AppSpins, Rule::R4),
        (Fault::CollectorSpinsWithoutPause, Rule::R5),
    ] {
        let mut runner = TestRunner::deterministic();
        let caught = (0..4000).any(|case| {
            let bursts = bursts().new_tree(&mut runner).unwrap().current();
            chaos(1 + case % 4, 4 + case % 13, Patience(1), &bursts, fault)
                .is_err_and(|broken| broken.rule == rule)
        });
        assert!(caught, "{fault:?} was not caught");
    }
}

#[test]
fn epochs_wrap_safely() {
    let mut world = World::new(2, 4, Patience(1), Drops::KeepUntilDone, Fault::None);
    for round in 0..70_000 {
        for request in [
            Request::New,
            Request::Write(1, 0, 2),
            Request::Write(1, 0, 0),
            Request::Drop(2),
        ] {
            if round % 7 == 0 {
                world.run(0, request).unwrap();
            }
        }
        world.run(2, Request::Collect).unwrap();
    }
}

#[test]
fn the_binary_speaks_the_protocol() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_solution"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    for (line, expected) in [
        ("app 1 1 4", "done"),
        ("rest", "store 9 2"),
        ("ok", "done"),
        ("read 1 0", "store 9 3"),
        ("ok", "get 1 0"),
        ("0", "store 9 4"),
        ("ok", "done 0"),
    ] {
        writeln!(input, "{line}").unwrap();
        assert_eq!(output.next().unwrap().unwrap(), expected);
    }
    drop(input);
    assert!(child.wait().unwrap().success());
}

#[test]
fn collections_end_when_nobody_moves() {
    for apps in 1..=4 {
        let mut world = World::new(apps, 16, Patience::USUAL, Drops::KeepUntilDone, Fault::None);
        for _ in 0..3 {
            world.run(apps, Request::Collect).unwrap();
            assert!(world.collect_steps < COLLECT_LIMIT * 3 / 4);
        }
    }
}
