use super::{Op, Program, Violation, World};
use proptest::prelude::*;
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    pub requests: &'static [u32],
    pub crashes: u32,
}

fn losses<P: Program>(world: &World<P>) -> Vec<World<P>> {
    let choices = world.loss_choices();
    let total: usize = choices.iter().map(|(_, c)| c.len()).product();
    assert!(total <= 4096, "too many loss choices to enumerate");
    (0..total)
        .map(|mut index| {
            let mut next = world.clone();
            next.crash(|_, c| {
                let value = c[index % c.len()];
                index /= c.len();
                value
            });
            next
        })
        .collect()
}

fn fingerprint<P: Program>(world: &World<P>) -> (u64, u64) {
    let hash = |salt: u8| {
        let mut hasher = DefaultHasher::new();
        (salt, world).hash(&mut hasher);
        hasher.finish()
    };
    (hash(0), hash(1))
}

pub fn explore<P: Program>(bounds: Bounds) -> Result<usize, Violation> {
    let start: World<P> = World::new(bounds.requests.len(), true);
    let mut seen = HashSet::from([fingerprint(&start)]);
    let mut todo = vec![start];
    while let Some(world) = todo.pop() {
        let mut next = Vec::new();
        for t in 0..world.size() {
            if world.is_down(t) {
                let mut after = world.clone();
                after.start(t);
                next.push(after);
            } else if world.is_busy(t) {
                world.solo(t)?;
                let mut after = world.clone();
                after.step(t)?;
                next.push(after);
            } else if world.issued[t] < bounds.requests[t] {
                let value = u32::try_from(t).unwrap() * 100 + world.issued[t] + 1;
                for op in [Op::Put(value), Op::Take] {
                    let mut after = world.clone();
                    after.request(t, op);
                    next.push(after);
                }
            }
        }
        if world.crashes < bounds.crashes {
            next.extend(losses(&world));
        }
        for after in next {
            if seen.insert(fingerprint(&after)) {
                todo.push(after);
            }
        }
    }
    Ok(seen.len())
}

#[derive(Clone, Debug)]
pub enum Act {
    Run {
        thread: usize,
        steps: usize,
        put: Option<u32>,
    },
    Solo(usize),
    Crash(Vec<usize>),
}

pub fn acts(crash_weight: u32) -> impl Strategy<Value = (usize, Vec<Act>)> {
    let put = prop_oneof![
        Just(None),
        (1u32..=1_000_000).prop_map(Some),
        (1u32..=3).prop_map(Some)
    ];
    let run = (0..4usize, 1..12usize, put).prop_map(|(thread, steps, put)| Act::Run {
        thread,
        steps,
        put,
    });
    let crash = prop::collection::vec(0..8usize, 8).prop_map(Act::Crash);
    let act = prop_oneof![
        40 => run,
        2 => (0..4usize).prop_map(Act::Solo),
        crash_weight => crash,
    ];
    (1..=4usize, prop::collection::vec(act, 0..400))
}

pub fn play<P: Program>(n: usize, acts: &[Act]) -> Result<World<P>, Violation> {
    let mut world: World<P> = World::new(n, false);
    for act in acts {
        match act {
            Act::Run { thread, steps, put } => {
                let t = thread % n;
                for _ in 0..*steps {
                    if world.is_down(t) {
                        world.start(t);
                    } else if world.is_busy(t) {
                        world.step(t)?;
                    } else if world.issued[t] < 40 {
                        world.request(t, put.map_or(Op::Take, Op::Put));
                    }
                }
            }
            Act::Solo(thread) => {
                let t = thread % n;
                if world.is_busy(t) {
                    world.solo(t)?;
                }
            }
            Act::Crash(picks) => {
                let mut at = 0;
                world.crash(|_, c| {
                    at += 1;
                    c[picks[at % picks.len()] % c.len()]
                });
            }
        }
    }
    for t in 0..n {
        if world.is_busy(t) {
            world.solo(t)?;
            while !world.step(t)? {}
        }
    }
    if world.crashes > 0 {
        world.crash(|_, c| c[0]);
    }
    for t in 0..n {
        if world.is_down(t) {
            world.start(t);
            world.solo(t)?;
            while !world.step(t)? {}
        }
    }
    for _ in 0..=160 {
        world.request(0, Op::Take);
        world.solo(0)?;
        while !world.step(0)? {}
    }
    Ok(world)
}
