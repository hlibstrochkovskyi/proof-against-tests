#[cfg(test)]
mod world;

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::process::{Command, Stdio};

    use proptest::prelude::*;
    use proptest::test_runner::{RngAlgorithm, TestRng, TestRunner};

    use crate::world::judge::{Broken, Judge, Req};
    use crate::world::search::{all_plans, explore, explore_all};
    use crate::world::{Bug, World};

    #[derive(Clone, Copy, Debug)]
    enum Act {
        Run { thread: usize, steps: usize },
        Freeze { survivor: usize },
        Crash { seed: u64 },
    }

    fn acts(crash_weight: u32, longest: usize) -> impl Strategy<Value = Vec<Act>> {
        let act = prop_oneof![
            60 => (0..4_usize, 1..12_usize).prop_map(|(thread, steps)| Act::Run { thread, steps }),
            6 => (0..4_usize).prop_map(|survivor| Act::Freeze { survivor }),
            crash_weight => any::<u64>().prop_map(|seed| Act::Crash { seed }),
        ];
        prop::collection::vec(act, 0..longest)
    }

    fn plans(longest: usize, values: u32) -> impl Strategy<Value = Vec<Vec<Req>>> {
        let request = prop_oneof![(1..=values).prop_map(Req::Put), Just(Req::Take)];
        prop::collection::vec(prop::collection::vec(request, 0..=longest), 1..=4)
    }

    fn full_plans() -> impl Strategy<Value = Vec<Vec<Req>>> {
        let request = prop_oneof![(1..=1_000_000_u32).prop_map(Req::Put), Just(Req::Take)];
        prop::collection::vec(prop::collection::vec(request, 40), 4)
    }

    fn play(mut world: World, acts: &[Act], extra_takes: usize) -> Result<(), Broken> {
        let threads = world.len();
        for act in acts {
            match *act {
                Act::Run { thread, steps } => {
                    for _ in 0..steps {
                        world.step(thread % threads)?;
                    }
                }
                Act::Freeze { survivor } => world.alone(survivor % threads, extra_takes)?,
                Act::Crash { seed } => world.crash(seed),
            }
        }
        world.finish_everything()?;
        world.crash(u64::MAX / 3);
        world.finish_everything()?;
        (0..threads).try_for_each(|t| world.alone(t, extra_takes))
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 3000, failure_persistence: None, ..ProptestConfig::default() })]

        #[test]
        fn short_random_lives_keep_every_rule(plans in plans(3, 3), acts in acts(6, 60)) {
            let world = World::new(Bug::None, Judge::exact(plans.len()), &plans);
            prop_assert_eq!(play(world, &acts, 13), Ok(()));
        }

        #[test]
        fn full_random_lives_keep_every_rule(plans in full_plans(), acts in acts(2, 400)) {
            let world = World::new(Bug::None, Judge::witness(4), &plans);
            prop_assert_eq!(play(world, &acts, 0), Ok(()));
        }
    }

    fn everything_holds(shape: &[usize], crashes: u32) {
        let states = explore_all(Bug::None, shape, crashes);
        println!("{shape:?} with {crashes} crashes: {states:?} states");
        assert!(states.unwrap() > 100);
    }

    #[test]
    fn all_schedules_of_one_thread() {
        everything_holds(&[4], 4);
    }

    #[test]
    fn all_schedules_of_two_threads() {
        everything_holds(&[2, 2], 2);
    }

    #[test]
    fn all_schedules_of_two_threads_and_many_crashes() {
        everything_holds(&[2, 1], 4);
    }

    #[test]
    fn all_schedules_of_three_threads() {
        everything_holds(&[1, 1, 1], 2);
    }

    #[test]
    fn all_schedules_of_four_threads() {
        everything_holds(&[1, 1, 1, 1], 0);
    }

    fn caught(bug: Bug, expected: Broken) {
        let found = all_plans(&[1, 1])
            .iter()
            .find_map(|plans| explore(bug, plans, 3).err())
            .unwrap();
        assert_eq!(found, expected, "{bug:?}");
    }

    #[test]
    fn r1_check_catches_a_missing_cas() {
        let plans = [vec![Req::Put(1), Req::Take], vec![Req::Put(2), Req::Take]];
        let found = explore(Bug::OverwritesInsteadOfCas, &plans, 0);
        assert_eq!(found, Err(Broken::NotAQueue));
    }

    #[test]
    fn r2_check_catches_a_missing_own_save() {
        caught(Bug::SkipsOwnSave, Broken::AnsweredRequestLost);
    }

    #[test]
    fn r2_check_catches_a_hole_before_a_saved_request() {
        caught(Bug::SkipsSavingPrevious, Broken::AnsweredRequestLost);
    }

    #[test]
    fn r3_check_catches_a_ready_that_is_not_safe() {
        caught(Bug::SkipsSaveInStart, Broken::DishonestReady);
    }

    #[test]
    fn r3_check_catches_a_request_that_returns_from_the_dead() {
        caught(Bug::SkipsSealInStart, Broken::DishonestReady);
    }

    #[test]
    fn r3_check_catches_a_wrong_count() {
        caught(Bug::CountsOneTooMany, Broken::DishonestReady);
    }

    #[test]
    fn r4_check_catches_waiting() {
        caught(Bug::WaitsForWriterToSave, Broken::Blocked);
    }

    #[test]
    fn r5_check_catches_many_saves() {
        caught(Bug::SavesSixTimes, Broken::TooManySaves);
    }

    fn random_lives_catch(bug: Bug) {
        let config = ProptestConfig {
            cases: 3000,
            failure_persistence: None,
            max_shrink_iters: 0,
            ..ProptestConfig::default()
        };
        let mut runner =
            TestRunner::new_with_rng(config, TestRng::deterministic_rng(RngAlgorithm::ChaCha));
        let result = runner.run(&(full_plans(), acts(2, 400)), |(plans, acts)| {
            let world = World::new(bug, Judge::witness(4), &plans);
            prop_assert_eq!(play(world, &acts, 0), Ok(()));
            Ok(())
        });
        assert!(result.is_err(), "{bug:?} went unnoticed");
    }

    #[test]
    fn full_random_lives_catch_every_bug() {
        for bug in [
            Bug::OverwritesInsteadOfCas,
            Bug::SkipsOwnSave,
            Bug::SkipsSavingPrevious,
            Bug::SkipsSaveInStart,
            Bug::SkipsSealInStart,
            Bug::CountsOneTooMany,
            Bug::WaitsForWriterToSave,
            Bug::SavesSixTimes,
        ] {
            random_lives_catch(bug);
        }
    }

    #[test]
    fn the_binary_speaks_like_the_machine() {
        let mut machine = solution::Machine::new();
        let mut line = "start 3 4".to_owned();
        let mut requests = ["put 1000000", "put 1", "take", "take", "take"].iter();
        let mut memory = vec![0_u32; 1024];
        let (mut input, mut expected) = (String::new(), String::new());
        loop {
            let said = machine.answer(&line);
            input.extend([line.as_str(), "\n"]);
            expected.extend([said.as_str(), "\n"]);
            let tokens: Vec<&str> = said.split(' ').collect();
            line = match tokens[..] {
                ["load", w] => memory[w.parse::<usize>().unwrap()].to_string(),
                ["cas", w, "0", new] => {
                    let cell = &mut memory[w.parse::<usize>().unwrap()];
                    assert_eq!(*cell, 0);
                    *cell = new.parse().unwrap();
                    "0".to_owned()
                }
                ["save", _] => "ok".to_owned(),
                _ => match requests.next() {
                    Some(request) => (*request).to_owned(),
                    None => break,
                },
            };
        }
        let answers: Vec<&str> = expected
            .lines()
            .filter(|l| l.starts_with("done") || l.starts_with("ready"))
            .collect();
        assert_eq!(
            answers,
            [
                "ready 0 0",
                "done",
                "done",
                "done 1000000",
                "done 1",
                "done 0"
            ]
        );
        let mut child = Command::new(env!("CARGO_BIN_EXE_solution"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
    }
}
