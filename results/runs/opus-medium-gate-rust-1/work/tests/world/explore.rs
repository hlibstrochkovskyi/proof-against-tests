use std::collections::HashSet;
use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
use std::sync::Mutex;

use super::{Broken, Budget, Checks, Program, World};

const SHARDS: u64 = 64;
const WORKERS: usize = 8;

type Shard = Mutex<HashSet<u64, BuildHasherDefault<DefaultHasher>>>;

struct Seen(Vec<Shard>);

impl Seen {
    fn insert(&self, print: u64) -> bool {
        let shard = usize::try_from(print % SHARDS).unwrap();
        self.0[shard].lock().unwrap().insert(print)
    }
}

fn expand<P: Program, const N: usize>(
    worlds: &[World<P, N>],
    seen: &Seen,
    checks: Checks,
) -> Result<Vec<World<P, N>>, Broken> {
    let hasher = BuildHasherDefault::<DefaultHasher>::default();
    let mut next = Vec::new();
    for world in worlds {
        world.inspect(checks)?;
        for step in world.moves() {
            let mut after = world.clone();
            after.apply(step)?;
            if seen.insert(hasher.hash_one(&after)) {
                next.push(after);
            }
        }
    }
    Ok(next)
}

pub fn explore<P: Program + Sync, const N: usize>(
    program: &P,
    budget: Budget,
    checks: Checks,
) -> Result<usize, Broken> {
    let seen = Seen((0..SHARDS).map(|_| Shard::default()).collect());
    let mut frontier = vec![World::<P, N>::new(program, budget)];
    let mut visited = 0;
    while !frontier.is_empty() {
        visited += frontier.len();
        let size = frontier.len().div_ceil(WORKERS);
        let parts: Vec<_> = std::thread::scope(|scope| {
            let workers: Vec<_> = frontier
                .chunks(size)
                .map(|part| scope.spawn(|| expand(part, &seen, checks)))
                .collect();
            workers
                .into_iter()
                .map(|worker| worker.join().unwrap())
                .collect()
        });
        frontier = parts
            .into_iter()
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .flatten()
            .collect();
    }
    Ok(visited)
}
