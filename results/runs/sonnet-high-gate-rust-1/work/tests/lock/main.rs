mod explore;
mod mutants;
mod protocol;
mod random;
mod transitions;
mod world;

use solution::Machine;
use world::{ALL_RULES, World};

fn every_schedule(start: World<Machine>) {
    let threads = start.threads.len();
    match explore::explore(start) {
        Ok(states) => println!("{threads} threads: {states} states"),
        Err(broken) => panic!("{:?}: {}", broken.rule, broken.what),
    }
}

fn threads(count: usize) -> World<Machine> {
    World::new(vec![Machine::new(); count], ALL_RULES)
}

#[test]
fn every_schedule_of_two_threads_with_endless_requests() {
    every_schedule(threads(2));
}

#[test]
fn every_schedule_of_three_threads_with_endless_requests() {
    every_schedule(threads(3));
}

#[test]
fn every_schedule_of_four_threads_locking_once_each() {
    every_schedule(threads(4).limited(1));
}
