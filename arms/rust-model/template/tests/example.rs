use proptest::prelude::*;
use stateright::{Checker, Model, Property};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Door {
    Inner,
    Outer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Act {
    Open(Door),
    Close(Door),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Airlock {
    inner: bool,
    outer: bool,
}

type Request = fn(&mut Airlock, Door, bool) -> bool;

fn request(airlock: &mut Airlock, door: Door, open: bool) -> bool {
    let (this, other) = match door {
        Door::Inner => (&mut airlock.inner, airlock.outer),
        Door::Outer => (&mut airlock.outer, airlock.inner),
    };
    if open && other {
        return false;
    }
    *this = open;
    true
}

fn request_unchecked(airlock: &mut Airlock, door: Door, open: bool) -> bool {
    match door {
        Door::Inner => airlock.inner = open,
        Door::Outer => airlock.outer = open,
    }
    true
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct World {
    code: Airlock,
    inner_open: bool,
    outer_open: bool,
    presses: u8,
}

struct Station {
    request: Request,
    presses: u8,
}

impl Model for Station {
    type State = World;
    type Action = Act;

    fn init_states(&self) -> Vec<World> {
        vec![World::default()]
    }

    fn actions(&self, world: &World, acts: &mut Vec<Act>) {
        if world.presses < self.presses {
            for door in [Door::Inner, Door::Outer] {
                acts.extend([Act::Open(door), Act::Close(door)]);
            }
        }
    }

    fn next_state(&self, last: &World, act: Act) -> Option<World> {
        let mut world = last.clone();
        world.presses += 1;
        let (door, open) = match act {
            Act::Open(door) => (door, true),
            Act::Close(door) => (door, false),
        };
        if (self.request)(&mut world.code, door, open) {
            match door {
                Door::Inner => world.inner_open = open,
                Door::Outer => world.outer_open = open,
            }
        }
        Some(world)
    }

    fn properties(&self) -> Vec<Property<Self>> {
        vec![Property::always(
            "one door stays shut",
            |_, world: &World| !(world.inner_open && world.outer_open),
        )]
    }
}

fn violation(request: Request) -> Option<Vec<Act>> {
    let checker = Station {
        request,
        presses: 8,
    }
    .checker()
    .spawn_bfs()
    .join();
    println!(
        "{} states, {} unique, depth {}",
        checker.state_count(),
        checker.unique_state_count(),
        checker.max_depth()
    );
    assert!(checker.is_done());
    checker
        .discovery("one door stays shut")
        .map(stateright::Path::into_actions)
}

#[test]
fn every_sequence_of_presses_is_safe() {
    assert_eq!(violation(request), None);
}

#[test]
fn the_model_catches_a_missing_interlock() {
    assert_eq!(
        violation(request_unchecked),
        Some(vec![Act::Open(Door::Inner), Act::Open(Door::Outer)])
    );
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn random_presses_never_open_both_doors(presses in prop::collection::vec((any::<bool>(), any::<bool>()), 0..50)) {
        let mut code = Airlock::default();
        for (inner, open) in presses {
            request(&mut code, if inner { Door::Inner } else { Door::Outer }, open);
            prop_assert!(!(code.inner && code.outer));
        }
    }
}
