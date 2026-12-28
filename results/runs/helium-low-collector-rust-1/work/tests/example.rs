use proptest::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Door {
    Inner,
    Outer,
}

#[derive(Clone, Copy, Debug)]
enum Act {
    Open(Door),
    Close(Door),
}

#[derive(Debug, Default)]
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

#[derive(Debug, Default)]
struct World {
    code: Airlock,
    inner_open: bool,
    outer_open: bool,
}

impl World {
    fn step(&mut self, request: Request, act: Act) {
        let (door, open) = match act {
            Act::Open(door) => (door, true),
            Act::Close(door) => (door, false),
        };
        if request(&mut self.code, door, open) {
            match door {
                Door::Inner => self.inner_open = open,
                Door::Outer => self.outer_open = open,
            }
        }
    }
}

fn first_unsafe_step(request: Request, acts: &[Act]) -> Option<usize> {
    let mut world = World::default();
    acts.iter().position(|&act| {
        world.step(request, act);
        world.inner_open && world.outer_open
    })
}

fn acts() -> impl Strategy<Value = Vec<Act>> {
    let door = prop_oneof![Just(Door::Inner), Just(Door::Outer)];
    let act = (door, any::<bool>()).prop_map(|(door, open)| {
        if open {
            Act::Open(door)
        } else {
            Act::Close(door)
        }
    });
    prop::collection::vec(act, 0..50)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn random_presses_never_open_both_doors(acts in acts()) {
        prop_assert_eq!(first_unsafe_step(request, &acts), None);
    }
}

#[test]
fn the_check_catches_a_missing_interlock() {
    let acts = [Act::Open(Door::Inner), Act::Open(Door::Outer)];
    assert_eq!(first_unsafe_step(request_unchecked, &acts), Some(1));
}
