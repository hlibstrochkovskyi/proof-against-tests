use proptest::prelude::*;
use solution::Machine;

use crate::world::{COLLECT_STEP_LIMIT, Request, Rule, Violation, World, require};

type Turn = (u8, u16, u8);

fn pick(requests: &[Request], choice: usize) -> Request {
    let kind = |r: &Request| match r {
        Request::Read(..) => 0,
        Request::Write(..) => 1,
        Request::New => 2,
        Request::Drop(_) => 3,
        Request::Rest => 4,
        Request::Collect => 5,
    };
    let wanted = [0, 0, 1, 1, 1, 2, 2, 3, 3, 4][choice % 10];
    let fitting: Vec<Request> = requests
        .iter()
        .copied()
        .filter(|r| kind(r) == wanted)
        .collect();
    let pool = if fitting.is_empty() {
        requests
    } else {
        &fitting
    };
    pool[(choice / 10) % pool.len()]
}

fn mix(choice: u16, turn: u8) -> usize {
    let seed = u32::from(choice) * 256 + u32::from(turn);
    usize::try_from(seed.wrapping_mul(2_654_435_761) >> 8).unwrap()
}

fn one_step(world: &mut World<Machine>, t: usize, choice: usize) -> Result<(), Violation> {
    if world.is_idle(t) {
        let request = pick(&world.requests(t), choice);
        world.start(t, request)
    } else {
        world.step(t, choice)
    }
}

fn chaos(world: &mut World<Machine>, schedule: &[Turn]) -> Result<(), Violation> {
    for &(thread, choice, burst) in schedule {
        let t = usize::from(thread) % world.threads();
        for k in 0..burst {
            one_step(world, t, mix(choice, k))?;
        }
    }
    Ok(())
}

fn fair(world: &mut World<Machine>, speeds: [u8; 5], choices: &[u16]) -> Result<u32, Violation> {
    let collector = world.collector();
    let goal = world.collects() + 3;
    let mut length = 0;
    let mut longest = 0;
    let mut turn = 0_usize;
    while world.collects() < goal {
        for (t, &speed) in speeds.iter().enumerate().take(world.threads()) {
            for _ in 0..speed {
                turn += 1;
                let choice = choices[turn % choices.len()];
                let choice = mix(choice, u8::try_from(turn % 251).unwrap());
                let before = world.collects();
                one_step(world, t, choice)?;
                if t == collector {
                    length += 1;
                    require(
                        length <= COLLECT_STEP_LIMIT,
                        Rule::R5,
                        "collect takes too long",
                    )?;
                    longest = longest.max(length);
                    if world.collects() != before {
                        length = 0;
                    }
                }
            }
        }
    }
    Ok(longest)
}

fn fresh(apps: u8, objects: u8) -> World<Machine> {
    World::new(&Machine::new(), Machine::new(), apps, objects)
}

fn schedule(turns: usize) -> impl Strategy<Value = Vec<Turn>> {
    let burst = prop_oneof![4 => 1_u8..5, 2 => 5_u8..25, 1 => 25_u8..120];
    prop::collection::vec((any::<u8>(), any::<u16>(), burst), 0..turns)
}

fn size() -> impl Strategy<Value = (u8, u8)> {
    (1_u8..=4, prop_oneof![2 => 4_u8..=7, 1 => 8_u8..=16])
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(20_000))]

    #[test]
    fn any_schedule_keeps_the_rules((apps, objects) in size(), turns in schedule(200)) {
        let mut world = fresh(apps, objects);
        prop_assert_eq!(chaos(&mut world, &turns), Ok(()));
        prop_assert_eq!(world.settle(), Ok(()));
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(3000))]

    #[test]
    fn collections_end_when_all_threads_take_turns(
        (apps, objects) in size(),
        turns in schedule(100),
        app_speeds in prop::array::uniform4(1_u8..40),
        collector_speed in 1_u8..4,
        choices in prop::collection::vec(any::<u16>(), 1..64),
    ) {
        let mut world = fresh(apps, objects);
        prop_assert_eq!(chaos(&mut world, &turns), Ok(()));
        let mut speeds = [1; 5];
        speeds[..usize::from(apps)].copy_from_slice(&app_speeds[..usize::from(apps)]);
        speeds[usize::from(apps)] = collector_speed;
        let longest = fair(&mut world, speeds, &choices);
        prop_assert!(longest.is_ok(), "{:?}", longest);
    }
}
