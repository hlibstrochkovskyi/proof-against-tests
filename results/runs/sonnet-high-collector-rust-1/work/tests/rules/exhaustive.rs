use crate::world::{Bounds, Explorer, Request, World};
use solution::Machine;

fn prepared(apps: u8, objects: u8, setup: &[(usize, Request)]) -> World<Machine> {
    let mut world = World::new(&Machine::new(), Machine::new(), apps, objects);
    for &(t, request) in setup {
        world.run(t, request).unwrap();
    }
    world
}

fn explore(name: &str, world: &World<Machine>, bounds: Bounds) {
    let mut explorer = Explorer::new(bounds);
    let result = explorer.explore(world);
    assert_eq!(result, Ok(()), "{name}: {:#?}", explorer.path);
    println!("{name}: {} states", explorer.states());
}

#[test]
fn one_app_from_the_start() {
    let bounds = Bounds {
        requests: [5, 0, 0],
        collects: 3,
        fields: 1,
    };
    explore("one app", &prepared(1, 4, &[]), bounds);
}

#[test]
fn two_apps_from_the_start() {
    let bounds = Bounds {
        requests: [3, 2, 0],
        collects: 2,
        fields: 1,
    };
    explore("two apps", &prepared(2, 4, &[]), bounds);
}

#[test]
fn two_apps_around_a_shared_object() {
    let setup = [
        (0, Request::New),
        (0, Request::Write(1, 0, 2)),
        (0, Request::Drop(2)),
    ];
    let bounds = Bounds {
        requests: [2, 2, 0],
        collects: 2,
        fields: 1,
    };
    explore("shared object", &prepared(2, 4, &setup), bounds);
}

#[test]
fn two_apps_around_a_chain() {
    let setup = [
        (0, Request::New),
        (0, Request::New),
        (0, Request::Write(2, 1, 3)),
        (0, Request::Write(1, 0, 2)),
        (0, Request::Drop(2)),
        (0, Request::Drop(3)),
    ];
    let bounds = Bounds {
        requests: [2, 2, 0],
        collects: 1,
        fields: 2,
    };
    explore("chain", &prepared(2, 4, &setup), bounds);
}

#[test]
fn one_app_using_both_fields() {
    let bounds = Bounds {
        requests: [4, 0, 0],
        collects: 3,
        fields: 2,
    };
    explore("both fields", &prepared(1, 4, &[]), bounds);
}

#[test]
fn three_apps_around_a_shared_object() {
    let setup = [
        (0, Request::New),
        (0, Request::Write(1, 0, 2)),
        (0, Request::Drop(2)),
    ];
    let bounds = Bounds {
        requests: [1, 1, 1],
        collects: 2,
        fields: 1,
    };
    explore("three apps", &prepared(3, 4, &setup), bounds);
}
