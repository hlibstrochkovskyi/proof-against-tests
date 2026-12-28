use crate::world::{Broken, Drops, Fault, Move, Request, Rule, World};
use solution::Patience;
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

const WORKERS: usize = 6;
const SHARDS: usize = 256;

#[derive(Clone, Debug, Hash)]
struct Node {
    world: World,
    budgets: Vec<u32>,
    collects: u32,
    fields: usize,
}

struct Bounds {
    patience: u16,
    objects: usize,
    fields: usize,
    setup: &'static [(usize, Request)],
    budgets: &'static [u32],
    collects: u32,
}

impl Node {
    fn start(bounds: &Bounds, fault: Fault) -> Result<Self, Broken> {
        let mut world = World::new(
            bounds.budgets.len(),
            bounds.objects,
            Patience(bounds.patience),
            Drops::KeepUntilDone,
            fault,
        );
        for &(thread, request) in bounds.setup {
            world.run(thread, request)?;
        }
        Ok(Self {
            world,
            budgets: bounds.budgets.to_vec(),
            collects: bounds.collects,
            fields: bounds.fields,
        })
    }

    fn moves(&self) -> Vec<Move> {
        let mut moves = Vec::new();
        let collector = self.world.collector();
        let is_quiet = |app: usize| self.world.is_idle(app) && self.budgets[app] == 0;
        if self.world.step_commutes(collector, is_quiet) {
            return vec![Move::Step(collector)];
        }
        for thread in 0..=collector {
            if self.world.is_taking(thread) {
                let free = self.world.free_objects();
                moves.extend(free.into_iter().map(|object| Move::Take(thread, object)));
            } else if !self.world.is_idle(thread) {
                moves.push(Move::Step(thread));
            } else if thread == collector {
                if self.collects > 0 {
                    moves.push(Move::Begin(thread, Request::Collect));
                }
            } else if self.budgets[thread] > 0 {
                let requests = self.world.requests(thread, self.fields);
                moves.extend(
                    requests
                        .into_iter()
                        .flatten()
                        .map(|request| Move::Begin(thread, request)),
                );
            }
        }
        moves
    }

    fn after(&self, action: Move) -> Result<Self, Broken> {
        let mut next = self.clone();
        match action {
            Move::Begin(_, Request::Collect) => next.collects -= 1,
            Move::Begin(thread, _) => next.budgets[thread] -= 1,
            Move::Step(_) | Move::Take(..) => {}
        }
        next.world.act(action)?;
        let collector = next.world.collector();
        if next.collects == 0 && next.world.is_idle(collector) {
            for thread in 0..collector {
                next.world.finish(thread)?;
            }
            next.budgets.fill(0);
        }
        next.world.collect_steps = 0;
        Ok(next)
    }

    fn fingerprint(&self) -> (u64, u64) {
        let mut first = DefaultHasher::new();
        self.hash(&mut first);
        let one = first.finish();
        0x9e37_79b9_u32.hash(&mut first);
        self.world.hash(&mut first);
        (one, first.finish())
    }
}

fn explore(bounds: &Bounds, fault: Fault) -> Result<usize, Broken> {
    let start = Node::start(bounds, fault)?;
    let visited: Vec<Mutex<HashSet<(u64, u64)>>> =
        (0..SHARDS).map(|_| Mutex::new(HashSet::new())).collect();
    let shared = Mutex::new(vec![start]);
    let open = AtomicUsize::new(1);
    let hungry = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let broken = Mutex::new(None);
    std::thread::scope(|scope| {
        for _ in 0..WORKERS {
            scope.spawn(|| {
                let mut local: Vec<Node> = Vec::new();
                while !stop.load(Ordering::SeqCst) && open.load(Ordering::SeqCst) > 0 {
                    let Some(node) = local.pop().or_else(|| shared.lock().unwrap().pop()) else {
                        hungry.fetch_add(1, Ordering::SeqCst);
                        std::thread::sleep(std::time::Duration::from_micros(50));
                        hungry.fetch_sub(1, Ordering::SeqCst);
                        continue;
                    };
                    for action in node.moves() {
                        match node.after(action) {
                            Ok(next) => {
                                let key = next.fingerprint();
                                let index = usize::try_from(key.1 % 256).unwrap();
                                if visited[index].lock().unwrap().insert(key) {
                                    open.fetch_add(1, Ordering::SeqCst);
                                    local.push(next);
                                }
                            }
                            Err(found) => {
                                *broken.lock().unwrap() = Some(found);
                                stop.store(true, Ordering::SeqCst);
                            }
                        }
                    }
                    if hungry.load(Ordering::SeqCst) > 0 && local.len() > 1 {
                        let half = local.len() / 2;
                        shared.lock().unwrap().extend(local.drain(..half));
                    }
                    open.fetch_sub(1, Ordering::SeqCst);
                }
            });
        }
    });
    match broken.into_inner().unwrap() {
        Some(found) => Err(found),
        None => Ok(visited
            .iter()
            .map(|shard| shard.lock().unwrap().len())
            .sum()),
    }
}

const CHAIN: &[(usize, Request)] = &[
    (0, Request::New),
    (0, Request::Write(1, 0, 2)),
    (0, Request::New),
    (0, Request::Write(2, 0, 3)),
    (0, Request::Drop(3)),
    (0, Request::Drop(2)),
];

const HELD_PAIR: &[(usize, Request)] = &[
    (0, Request::New),
    (0, Request::Write(1, 0, 2)),
    (1, Request::Read(1, 0)),
];

const ONE_APP: Bounds = Bounds {
    patience: 1,
    objects: 3,
    fields: 2,
    setup: CHAIN,
    budgets: &[3],
    collects: 2,
};

const TWO_APPS_CHAIN: Bounds = Bounds {
    patience: 1,
    objects: 3,
    fields: 1,
    setup: CHAIN,
    budgets: &[2, 1],
    collects: 2,
};

const TWO_APPS_HOLDING: Bounds = Bounds {
    patience: 0,
    objects: 3,
    fields: 1,
    setup: HELD_PAIR,
    budgets: &[1, 2],
    collects: 1,
};

const TWO_BUSY_APPS: Bounds = Bounds {
    patience: 0,
    objects: 3,
    fields: 1,
    setup: CHAIN,
    budgets: &[2, 2],
    collects: 2,
};

const THREE_APPS: Bounds = Bounds {
    patience: 0,
    objects: 3,
    fields: 1,
    setup: CHAIN,
    budgets: &[1, 1, 1],
    collects: 1,
};

fn explore_all(bounds: &Bounds) {
    let states = explore(bounds, Fault::None);
    println!("{states:?} states");
    assert!(states.is_ok_and(|count| count > 1000));
}

#[test]
fn every_schedule_of_one_app() {
    explore_all(&ONE_APP);
}

#[test]
fn every_schedule_of_two_apps_on_a_chain() {
    explore_all(&TWO_APPS_CHAIN);
}

#[test]
fn every_schedule_of_two_apps_holding_objects() {
    explore_all(&TWO_APPS_HOLDING);
}

#[test]
fn every_schedule_of_two_busy_apps() {
    explore_all(&TWO_BUSY_APPS);
}

#[test]
fn every_schedule_of_three_apps() {
    explore_all(&THREE_APPS);
}

#[test]
fn planted_bugs_are_caught() {
    for (fault, rule) in [
        (Fault::LosesShades, Rule::R1),
        (Fault::LosesHolds, Rule::R1),
        (Fault::HandshakeSeesNobody, Rule::R1),
        (Fault::ForgetsToUnlist, Rule::R1),
        (Fault::NeverStopsHolding, Rule::R2),
        (Fault::PutsTwice, Rule::R3),
        (Fault::NeverPuts, Rule::R3),
        (Fault::PutsWrongValue, Rule::R3),
        (Fault::ReadsWrongValue, Rule::R3),
        (Fault::AppSpins, Rule::R4),
        (Fault::CollectorSpinsWithoutPause, Rule::R5),
    ] {
        let caught = [&ONE_APP, &TWO_APPS_CHAIN]
            .into_iter()
            .filter_map(|bounds| explore(bounds, fault).err())
            .any(|broken| broken.rule == rule);
        assert!(caught, "{fault:?} was not caught");
    }
}

#[test]
#[ignore = "bounds come from the environment"]
fn every_schedule_within_chosen_bounds() {
    let numbers = |name: &str| -> Vec<u32> {
        let text = std::env::var(name).unwrap();
        text.split(',').map(|part| part.parse().unwrap()).collect()
    };
    let shape = numbers("SHAPE");
    let budgets: &'static [u32] = numbers("BUDGETS").leak();
    explore_all(&Bounds {
        patience: u16::try_from(shape[0]).unwrap(),
        objects: usize::try_from(shape[1]).unwrap(),
        fields: usize::try_from(shape[2]).unwrap(),
        collects: shape[3],
        setup: [CHAIN, HELD_PAIR][usize::try_from(shape[4]).unwrap()],
        budgets,
    });
}
