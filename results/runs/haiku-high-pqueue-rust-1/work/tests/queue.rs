#[cfg(test)]
mod common;

use common::{Req, Sim, linearizable};
use proptest::collection::vec;
use proptest::prelude::*;

#[derive(Clone, Debug)]
enum Act {
    Step(usize),
    Burst(usize, usize),
    Crash(Vec<u8>),
}

#[derive(Clone, Debug)]
struct Case {
    scripts: Vec<Vec<Req>>,
    acts: Vec<Act>,
    final_crash: Vec<u8>,
}

fn request() -> impl Strategy<Value = Req> {
    prop_oneof![Just(Req::Put), Just(Req::Take)]
}

fn crash_choice() -> impl Strategy<Value = u8> {
    prop_oneof![
        2 => Just(0_u8),
        1 => any::<u8>(),
    ]
}

fn act() -> impl Strategy<Value = Act> {
    prop_oneof![
        10 => (0_usize..64).prop_map(Act::Step),
        10 => (0_usize..64, 1_usize..=40).prop_map(|(pick, length)| Act::Burst(pick, length)),
        3 => vec(crash_choice(), 1..=16).prop_map(Act::Crash),
    ]
}

fn case() -> impl Strategy<Value = Case> {
    (
        1_usize..=4,
        vec(vec(request(), 0..=6), 4),
        vec(act(), 0..=200),
        vec(crash_choice(), 1..=16),
    )
        .prop_map(|(threads, scripts, acts, final_crash)| Case {
            scripts: scripts.into_iter().take(threads).collect(),
            acts,
            final_crash,
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(5000))]

    #[test]
    fn every_schedule_with_crashes_is_a_fifo_queue(case in case()) {
        let mut sim = Sim::new(case.scripts.clone());
        sim.start_epoch();
        for act in &case.acts {
            match act {
                Act::Step(selector) => {
                    sim.step(*selector);
                }
                Act::Burst(selector, length) => {
                    sim.burst(*selector, *length);
                }
                Act::Crash(choices) => {
                    sim.crash(choices);
                    sim.start_epoch();
                }
            }
        }
        sim.run_to_completion();
        sim.append(0, &[Req::Take; 24]);
        sim.crash(&case.final_crash);
        sim.start_epoch();
        sim.run_to_completion();
        prop_assert!(sim.finished());
        prop_assert!(linearizable(&sim.records));
    }

    #[test]
    fn a_lone_thread_finishes_within_bounds(case in case(), pick in 0_usize..64) {
        let mut sim = Sim::new(case.scripts.clone());
        sim.start_epoch();
        for act in &case.acts {
            match act {
                Act::Step(selector) => {
                    sim.step(*selector);
                }
                Act::Burst(selector, length) => {
                    sim.burst(*selector, *length);
                }
                Act::Crash(choices) => {
                    sim.crash(choices);
                    sim.start_epoch();
                }
            }
        }
        let ready = sim.ready_threads();
        if let Some(&thread) = ready.get(pick % ready.len().max(1)) {
            let solo = sim.solo(thread);
            prop_assert!(solo.steps <= 3000, "a request took {} steps", solo.steps);
            if !solo.starting {
                prop_assert!(solo.saves <= 10, "a request used {} saves", solo.saves);
            }
        }
    }
}
