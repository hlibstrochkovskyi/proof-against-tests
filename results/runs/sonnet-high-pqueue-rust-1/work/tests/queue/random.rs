use proptest::prelude::*;
use proptest::test_runner::{TestCaseError, TestError, TestRunner};
use solution::Machine;

use crate::monitor::Req;
use crate::process::Program;
use crate::world::{Rule, Violation, World};

#[derive(Clone, Debug)]
pub enum Event {
    Run { thread: usize, steps: usize },
    Crash(Vec<usize>),
    Probe(usize),
}

#[derive(Clone, Debug)]
pub struct Case {
    scripts: Vec<Vec<bool>>,
    base: usize,
    events: Vec<Event>,
}

#[derive(Clone, Copy)]
pub struct Shape {
    requests: usize,
    burst: usize,
    events: usize,
}

pub const SHORT: Shape = Shape {
    requests: 8,
    burst: 16,
    events: 200,
};

const CROWDED: Shape = Shape {
    requests: 3,
    burst: 4,
    events: 120,
};

const LONG: Shape = Shape {
    requests: 40,
    burst: 200,
    events: 250,
};

pub fn cases(shape: Shape) -> impl Strategy<Value = Case> {
    let script = prop::collection::vec(any::<bool>(), 0..=shape.requests);
    let event = prop_oneof![
        16 => (0..4usize, 1..=shape.burst)
            .prop_map(|(thread, steps)| Event::Run { thread, steps }),
        2 => prop::collection::vec(0..8usize, 1..6).prop_map(Event::Crash),
        1 => (0..4usize).prop_map(Event::Probe),
    ];
    (
        prop::collection::vec(script, 1..=4),
        0..=1usize,
        prop::collection::vec(event, 0..shape.events),
    )
        .prop_map(|(scripts, base, events)| Case {
            scripts,
            base,
            events,
        })
}

fn requests(scripts: &[Vec<bool>]) -> Vec<Vec<Req>> {
    let mut next = 0;
    scripts
        .iter()
        .map(|script| {
            script
                .iter()
                .map(|&put| {
                    next += 1;
                    if put { Req::Put(next) } else { Req::Take }
                })
                .collect()
        })
        .collect()
}

pub fn play<P: Program>(fresh: P, case: &Case) -> Result<(), Violation> {
    let mut world = World::new(fresh, requests(&case.scripts), case.base);
    let count = world.count();
    for event in &case.events {
        match event {
            Event::Run { thread, steps } => {
                for _ in 0..*steps {
                    world.step(thread % count)?;
                }
            }
            Event::Crash(picks) => {
                let survivors: Vec<(usize, u32)> = world
                    .uncertain()
                    .into_iter()
                    .zip(picks.iter().cycle())
                    .map(|((word, may), pick)| (word, may[pick % may.len()]))
                    .collect();
                world.crash(&survivors);
            }
            Event::Probe(thread) => {
                world.probe(thread % count)?;
            }
        }
    }
    world.settle_and_drain()
}

pub fn search<P: Program>(fresh: &P, shape: Shape, rule: Rule) -> Option<String> {
    let mut runner = TestRunner::new_with_rng(
        ProptestConfig {
            cases: 4000,
            max_shrink_iters: 200,
            failure_persistence: None,
            ..ProptestConfig::default()
        },
        TestRunner::deterministic().new_rng(),
    );
    let result = runner.run(&cases(shape), |case| match play(fresh.clone(), &case) {
        Err(violation) if violation.rule == rule => Err(TestCaseError::fail(violation.what)),
        Ok(()) | Err(_) => Ok(()),
    });
    match result {
        Err(TestError::Fail(reason, _)) => Some(reason.to_string()),
        Err(TestError::Abort(_)) | Ok(()) => None,
    }
}

fn check(case: &Case) -> Result<(), TestCaseError> {
    play(Machine::new(), case).map_err(|v| TestCaseError::fail(format!("{:?}: {}", v.rule, v.what)))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(20_000))]

    #[test]
    fn short_scripts_keep_every_rule(case in cases(SHORT)) {
        check(&case)?;
    }

    #[test]
    fn crowded_schedules_keep_every_rule(case in cases(CROWDED)) {
        check(&case)?;
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn whole_lives_keep_every_rule(case in cases(LONG)) {
        check(&case)?;
    }
}

#[test]
fn a_full_history_stays_within_the_limits() {
    let script = |t: u32| {
        (0..39)
            .map(|i| {
                if t < 3 {
                    Req::Put(t * 100 + i + 1)
                } else {
                    Req::Take
                }
            })
            .collect()
    };
    let mut world = World::new(Machine::new(), (0..4).map(script).collect(), 0);
    let mut worst = (0, 0);
    for round in 0..4 * 40 {
        let t = round % 4;
        world.step(t).unwrap();
        while world.busy(t) {
            let cost = world.probe(t).unwrap();
            worst = (worst.0.max(cost.steps), worst.1.max(cost.saves));
            world.step(t).unwrap();
        }
    }
    world.crash(&[]);
    for t in 0..4 {
        let cost = world.probe(t).unwrap();
        worst = (worst.0.max(cost.steps), worst.1.max(cost.saves));
    }
    world.settle_and_drain().unwrap();
    assert!(worst.0 <= 170, "steps {}", worst.0);
    assert!(worst.1 <= 2, "saves {}", worst.1);
}
