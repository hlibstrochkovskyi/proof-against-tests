use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use super::judge::{Broken, Judge, Req};
use super::{Bug, World};

fn fingerprint(world: &World, crashes: u32) -> (u64, u64) {
    let half = |salt: u8| {
        let mut hasher = DefaultHasher::new();
        (salt, world, crashes).hash(&mut hasher);
        hasher.finish()
    };
    (half(1), half(2))
}

pub fn all_plans(shape: &[usize]) -> Vec<Vec<Vec<Req>>> {
    let total: usize = shape.iter().sum();
    (0..1_u32 << total)
        .map(|bits| {
            let mut index = 0;
            shape
                .iter()
                .map(|&len| {
                    (0..len)
                        .map(|_| {
                            index += 1;
                            if bits >> (index - 1) & 1 == 1 {
                                Req::Put(index)
                            } else {
                                Req::Take
                            }
                        })
                        .collect()
                })
                .collect()
        })
        .collect()
}

pub fn explore(bug: Bug, plans: &[Vec<Req>], crashes: u32) -> Result<usize, Broken> {
    let drain = plans.iter().map(Vec::len).sum::<usize>() + 1;
    let first = World::new(bug, Judge::exact(plans.len()), plans);
    let mut seen = HashSet::from([fingerprint(&first, crashes)]);
    let mut open = vec![(first, crashes)];
    while let Some((world, crashes)) = open.pop() {
        let mut next = Vec::new();
        for t in 0..world.len() {
            world.alone(t, if t == 0 { drain } else { 0 })?;
            if !world.finished(t) {
                let mut after = world.clone();
                after.step(t)?;
                next.push((after, crashes));
            }
        }
        if let Some(left) = crashes.checked_sub(1) {
            next.extend(world.every_crash().into_iter().map(|w| (w, left)));
        }
        for (world, crashes) in next {
            if seen.insert(fingerprint(&world, crashes)) {
                open.push((world, crashes));
            }
        }
    }
    Ok(seen.len())
}

pub fn explore_all(bug: Bug, shape: &[usize], crashes: u32) -> Result<usize, Broken> {
    let plans = all_plans(shape);
    let next = AtomicUsize::new(0);
    let work = || {
        let mut states = 0;
        while let Some(plan) = plans.get(next.fetch_add(1, Ordering::Relaxed)) {
            states += explore(bug, plan, crashes)?;
        }
        Ok(states)
    };
    thread::scope(|scope| {
        let workers: Vec<_> = (0..4).map(|_| scope.spawn(work)).collect();
        workers.into_iter().map(|w| w.join().unwrap()).sum()
    })
}
