mod world;

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};

use world::{Act, Mutant, Request, Rule, Violation, World};

fn print(world: &World) -> u128 {
    let half = |salt: u8| {
        let mut hasher = DefaultHasher::new();
        salt.hash(&mut hasher);
        world.hash(&mut hasher);
        u128::from(hasher.finish())
    };
    half(0) << 64 | half(1)
}

fn explore(start: World) -> Result<usize, Violation> {
    let mut known = HashSet::from([print(&start)]);
    let mut open = vec![start];
    while let Some(world) = open.pop() {
        for act in world.acts() {
            let mut next = world.clone();
            next.apply(act)?;
            if known.insert(print(&next)) {
                assert!(known.len() < 30_000_000, "too many states");
                open.push(next);
            }
        }
    }
    Ok(known.len())
}

fn run(world: &mut World, app: usize, request: Request, take: u8) {
    world.apply(Act::Start(app, request)).unwrap();
    while world.requests(app).is_empty() {
        world.apply(Act::Step(app, take)).unwrap();
    }
}

fn chain(apps: u8, mutant: Mutant) -> World {
    let mut world = World::new(apps, 4, 100, 0, false, mutant);
    run(&mut world, 0, Request::New, 0);
    run(&mut world, 0, Request::New, 0);
    run(&mut world, 0, Request::Write(2, 0, 3), 0);
    run(&mut world, 0, Request::Write(1, 0, 2), 0);
    run(&mut world, 0, Request::Drop(3), 0);
    run(&mut world, 0, Request::Drop(2), 0);
    world
}

fn check(name: &str, world: World) {
    match explore(world) {
        Ok(states) => println!("{name}: {states} states"),
        Err(v) => panic!("{name}: {:?} {}", v.rule, v.what),
    }
}

#[test]
fn one_app_from_an_empty_heap() {
    check("empty", World::new(1, 4, 4, 2, false, Mutant::None));
}

#[test]
fn one_app_from_a_chain() {
    let mut world = chain(1, Mutant::None);
    world.refill(4, 2);
    check("chain", world);
}

#[test]
fn two_apps_from_a_chain() {
    let mut world = chain(2, Mutant::None);
    world.refill(2, 1);
    check("two apps", world);
}

#[test]
fn every_schedule_catches_a_missing_grace_period() {
    let mut world = chain(1, Mutant::NoGrace);
    world.refill(4, 2);
    assert!(matches!(explore(world), Err(v) if v.rule == Rule::R1));
}

#[test]
fn every_schedule_catches_ignored_shades() {
    let mut world = chain(1, Mutant::NoShades);
    world.refill(4, 2);
    assert!(matches!(explore(world), Err(v) if v.rule == Rule::R1));
}
