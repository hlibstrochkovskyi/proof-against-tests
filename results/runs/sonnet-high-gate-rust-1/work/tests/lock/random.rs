use proptest::prelude::*;
use proptest::test_runner::{TestCaseError, TestRunner};
use solution::Machine;
use solution::state::{Mode, THREADS};

use crate::world::{Action, Broken, Program, Rule, World};

const CASES: u32 = 1500;

#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Go { burst: u8 },
    Spurious,
    Cancel,
}

#[derive(Clone, Copy, Debug)]
pub struct Choice {
    thread: usize,
    kind: Kind,
    pick: u8,
}

pub fn schedules() -> impl Strategy<Value = Vec<Choice>> {
    let kind = prop_oneof![
        8 => (1u8..12).prop_map(|burst| Kind::Go { burst }),
        1 => Just(Kind::Spurious),
        2 => Just(Kind::Cancel),
    ];
    let choice = (0..THREADS, kind, any::<u8>()).prop_map(|(thread, kind, pick)| Choice {
        thread,
        kind,
        pick,
    });
    prop::collection::vec(choice, 0..300)
}

fn wanted(action: Action, choice: Choice) -> bool {
    let thread = choice.thread;
    match (action, choice.kind) {
        (Action::Call(i, _) | Action::Step(i, _), Kind::Go { .. })
        | (Action::Spurious(i), Kind::Spurious)
        | (Action::Cancel(i), Kind::Cancel) => i == thread,
        (
            Action::Call(..) | Action::Step(..) | Action::Spurious(_) | Action::Cancel(_),
            Kind::Go { .. } | Kind::Spurious | Kind::Cancel,
        ) => false,
    }
}

pub fn replay<P: Program>(mut world: World<P>, schedule: &[Choice]) -> Result<(), Broken> {
    for &choice in schedule {
        let times = match choice.kind {
            Kind::Go { burst } => burst,
            Kind::Spurious | Kind::Cancel => 1,
        };
        for _ in 0..times {
            let mut actions = world.actions();
            actions.retain(|&action| wanted(action, choice));
            if matches!(actions.first(), Some(Action::Call(_, Mode::Read))) {
                let writes = choice.pick % 3 == 0;
                actions.retain(|&action| {
                    matches!(action, Action::Call(_, mode) if (mode == Mode::Write) == writes)
                });
            }
            if actions.is_empty() {
                break;
            }
            world.apply(actions[usize::from(choice.pick) % actions.len()])?;
            world.solo_checks()?;
        }
    }
    Ok(())
}

pub fn search<P: Program>(start: &World<P>) -> Result<(), String> {
    let config = ProptestConfig {
        cases: CASES,
        failure_persistence: None,
        ..ProptestConfig::default()
    };
    TestRunner::new(config)
        .run(&schedules(), |schedule| {
            replay(start.clone(), &schedule).map_err(|broken| {
                TestCaseError::fail(format!("{:?}: {}", broken.rule, broken.what))
            })
        })
        .map_err(|error| error.to_string())
}

fn holds(rules: &'static [Rule]) {
    let start = World::new(vec![Machine::new(); THREADS], rules);
    if let Err(report) = search(&start) {
        panic!("{report}");
    }
}

#[test]
fn r1_exclusion_on_random_schedules() {
    holds(&[Rule::R1]);
}

#[test]
fn r2_no_needless_sleep_on_random_schedules() {
    holds(&[Rule::R2]);
}

#[test]
fn r3_first_come_first_served_on_random_schedules() {
    holds(&[Rule::R3]);
}

#[test]
fn r4_readers_share_on_random_schedules() {
    holds(&[Rule::R4]);
}

#[test]
fn r5_no_busy_waiting_on_random_schedules() {
    holds(&[Rule::R5]);
}

#[test]
fn r6_quiet_when_free_on_random_schedules() {
    holds(&[Rule::R6]);
}
