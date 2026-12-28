use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};

use solution::Machine;

use crate::monitor::Req;
use crate::process::Program;
use crate::world::{Violation, World};

fn fingerprint<T: Hash>(state: &T) -> u128 {
    let mut low = DefaultHasher::new();
    let mut high = DefaultHasher::new();
    high.write_u8(1);
    state.hash(&mut low);
    state.hash(&mut high);
    (u128::from(high.finish()) << 64) | u128::from(low.finish())
}

fn choices(uncertain: &[(usize, Vec<u32>)]) -> Vec<Vec<(usize, u32)>> {
    uncertain
        .iter()
        .fold(vec![Vec::new()], |partial, (word, may)| {
            partial
                .iter()
                .flat_map(|chosen| {
                    may.iter().map(|&value| {
                        let mut next = chosen.clone();
                        next.push((*word, value));
                        next
                    })
                })
                .collect()
        })
}

pub fn explore<P: Program>(
    fresh: P,
    scripts: Vec<Vec<Req>>,
    crashes: usize,
) -> Result<usize, Violation> {
    let mut seen = HashSet::new();
    let mut todo = vec![(World::new(fresh, scripts, 0), crashes)];
    while let Some((world, crashes)) = todo.pop() {
        if !seen.insert(fingerprint(&(&world, crashes))) {
            continue;
        }
        let mut finished = true;
        for t in 0..world.count() {
            world.probe(t)?;
            if world.can_step(t) {
                finished = false;
                let mut next = world.clone();
                next.step(t)?;
                todo.push((next, crashes));
            }
        }
        if crashes > 0 {
            for survivors in choices(&world.uncertain()) {
                let mut next = world.clone();
                next.crash(&survivors);
                todo.push((next, crashes - 1));
            }
        }
        if finished {
            world.clone().settle_and_drain()?;
        }
    }
    Ok(seen.len())
}

fn holds(scripts: Vec<Vec<Req>>, crashes: usize) {
    match explore(Machine::new(), scripts, crashes) {
        Ok(states) => println!("{states} states"),
        Err(v) => panic!("{:?}: {}", v.rule, v.what),
    }
}

use Req::{Put, Take};

#[test]
fn two_threads_each_putting_and_taking_with_two_crashes() {
    holds(vec![vec![Put(1), Take], vec![Put(2), Take]], 2);
}

#[test]
fn a_producer_and_a_consumer_with_two_crashes() {
    holds(vec![vec![Put(1), Put(1_000_000)], vec![Take, Take]], 2);
}

#[test]
fn one_thread_with_four_requests_and_four_crashes() {
    holds(vec![vec![Put(1), Put(2), Take, Take]], 4);
}

#[test]
fn three_threads_with_one_request_each_and_two_crashes() {
    holds(vec![vec![Put(1)], vec![Put(2)], vec![Take]], 2);
}

#[test]
fn four_threads_with_one_request_each_and_no_crash() {
    holds(vec![vec![Put(1)], vec![Put(2)], vec![Take], vec![Take]], 0);
}
