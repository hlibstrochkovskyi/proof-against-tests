#[cfg(test)]
mod world;

#[cfg(test)]
mod rules {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};

    use proptest::prelude::*;
    use proptest::test_runner::{Config, TestCaseError, TestError, TestRunner};
    use solution::Machine;

    use crate::world::explore::explore;
    use crate::world::faulty::{Fault, Faulty};
    use crate::world::{Broken, Budget, Checks, Mode, Move, Program, Stage, World};

    const FAULTS: [(Fault, Broken); 8] = [
        (Fault::BelievesEveryCas, Broken::Exclusion),
        (Fault::ForgetsWake, Broken::SleepsForNothing),
        (Fault::ForgetsSignal, Broken::SleepsForNothing),
        (Fault::JumpsQueue, Broken::Overtaken),
        (Fault::ReadsLikeAWriter, Broken::ReaderWaits),
        (Fault::Spins, Broken::BusyWaiting),
        (Fault::AlwaysWakes, Broken::NoisyWhenFree),
        (Fault::IgnoresCancel, Broken::Protocol),
    ];

    #[derive(Clone, Copy, Debug)]
    enum Act {
        Go { mode: Mode, pick: usize },
        Disturb,
        LosePatience,
    }

    fn acts() -> impl Strategy<Value = Vec<(usize, Act)>> {
        let mode = prop_oneof![2 => Just(Mode::Read), 1 => Just(Mode::Write)];
        let act = prop_oneof![
            20 => (mode, 0_usize..6).prop_map(|(mode, pick)| Act::Go { mode, pick }),
            1 => Just(Act::Disturb),
            1 => Just(Act::LosePatience),
        ];
        prop::collection::vec((0_usize..6, act), 0..600)
    }

    fn choose<P: Program>(world: &World<P, 6>, thread: usize, act: Act) -> Option<Move> {
        match (world.stage(thread), act) {
            (Stage::Between(None), Act::Go { mode, .. }) => Some(Move::Start(thread, mode)),
            (Stage::Between(Some(_)), Act::Go { .. }) => Some(Move::Unlock(thread)),
            (Stage::Busy { .. }, Act::Go { pick, .. }) => Some(Move::Run { thread, pick }),
            (Stage::Asleep { .. }, Act::Disturb) => Some(Move::WakeForNoReason(thread)),
            (Stage::Asleep { .. }, Act::LosePatience) => Some(Move::Cancel(thread)),
            _ => None,
        }
    }

    fn play<P: Program>(program: &P, checks: Checks, acts: &[(usize, Act)]) -> Result<(), Broken> {
        let mut world = World::<P, 6>::new(program, Budget::Endless);
        world.inspect(checks)?;
        for &(thread, act) in acts {
            if let Some(step) = choose(&world, thread, act) {
                world.apply(step)?;
                world.inspect(checks)?;
            }
        }
        for thread in (0..6).cycle().take(6 * 60) {
            if matches!(world.stage(thread), Stage::Busy { .. }) {
                world.apply(Move::Run { thread, pick: 0 })?;
                world.inspect(checks)?;
            }
        }
        Ok(())
    }

    fn random_result<P: Program>(program: &P, checks: Checks, cases: u32) -> Option<String> {
        let mut runner = TestRunner::new(Config {
            cases,
            failure_persistence: None,
            ..Config::default()
        });
        let result = runner.run(&acts(), |acts| {
            play(program, checks, &acts)
                .map_err(|broken| TestCaseError::fail(format!("{broken:?}")))
        });
        match result {
            Ok(()) => None,
            Err(TestError::Fail(reason, acts)) => {
                println!("{reason} after {acts:?}");
                Some(reason.message().to_owned())
            }
            Err(TestError::Abort(reason)) => Some(format!("aborted: {reason}")),
        }
    }

    #[test]
    fn every_schedule_of_three_threads_and_of_four_that_lock_once_keeps_every_rule() {
        let machine = Machine::new();
        for (threads, result) in [
            (1, explore::<_, 1>(&machine, Budget::Endless, Checks::All)),
            (2, explore::<_, 2>(&machine, Budget::Endless, Checks::All)),
            (3, explore::<_, 3>(&machine, Budget::Endless, Checks::All)),
            (4, explore::<_, 4>(&machine, Budget::Locks(1), Checks::All)),
        ] {
            println!("{threads} threads: {result:?}");
            assert!(result.is_ok(), "{threads} threads: {result:?}");
        }
    }

    #[test]
    fn random_schedules_of_six_threads_keep_every_rule() {
        assert_eq!(random_result(&Machine::new(), Checks::All, 20_000), None);
    }

    #[test]
    fn exploring_catches_every_planted_bug() {
        for (fault, broken) in FAULTS {
            assert_eq!(
                explore::<_, 3>(&Faulty::new(fault), Budget::Endless, Checks::Only(broken)),
                Err(broken),
                "{fault:?}"
            );
        }
    }

    #[test]
    fn random_schedules_catch_every_planted_bug() {
        for (fault, broken) in FAULTS {
            let found = random_result(&Faulty::new(fault), Checks::Only(broken), 1000);
            assert_eq!(found, Some(format!("{broken:?}")), "{fault:?}");
        }
    }

    #[test]
    fn the_binary_speaks_the_protocol() {
        let mut child = Command::new(env!("CARGO_BIN_EXE_solution"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut requests = child.stdin.take().unwrap();
        let mut answers = BufReader::new(child.stdout.take().unwrap()).lines();
        for (request, answer) in [
            ("thread 3", "done"),
            ("lock_read", "cas 0 0 6"),
            ("5", "cas 0 5 101"),
            ("5", "store 3 0"),
            ("ok", "load 0"),
            ("101", "wait 3 0"),
            ("cancel", "cas 0 101 5"),
            ("101", "gave_up"),
            ("lock_write", "cas 0 0 7"),
            ("0", "done"),
            ("unlock", "cas 0 7 0"),
            ("199", "cas 0 199 12"),
            ("199", "store 6 1"),
            ("ok", "wake 6 1"),
            ("1", "done"),
        ] {
            writeln!(requests, "{request}").unwrap();
            assert_eq!(answers.next().unwrap().unwrap(), answer, "{request}");
        }
        drop(requests);
        assert!(answers.next().is_none());
        assert!(child.wait().unwrap().success());
    }
}
