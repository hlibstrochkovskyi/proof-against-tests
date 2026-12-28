use std::collections::{HashMap, HashSet};

use crate::world::{Broken, Program, Status, World};

type Key = [u32; 7];

pub struct Explorer<P> {
    locals: Vec<HashMap<(P, Status), u32>>,
}

impl<P: Program> Explorer<P> {
    fn key(&mut self, world: &World<P>) -> Key {
        let mut key = [0; 7];
        key[6] = world.memory;
        for (i, thread) in world.threads.iter().enumerate() {
            let known = &mut self.locals[i];
            let next = u32::try_from(known.len()).unwrap();
            let id = *known
                .entry((thread.program.clone(), thread.status))
                .or_insert(next);
            assert!(id < 1 << 22);
            key[i] = id << 10
                | u32::from(thread.requests) << 7
                | u32::from(thread.must_follow) << 1
                | u32::from(thread.alone);
        }
        key
    }
}

pub fn explore<P: Program>(start: World<P>) -> Result<usize, Broken> {
    let mut explorer = Explorer {
        locals: start.threads.iter().map(|_| HashMap::new()).collect(),
    };
    let mut seen = HashSet::new();
    seen.insert(explorer.key(&start));
    start.solo_checks()?;
    let mut todo = vec![start];
    while let Some(world) = todo.pop() {
        for action in world.actions() {
            let mut next = world.clone();
            next.apply(action)?;
            if seen.insert(explorer.key(&next)) {
                next.solo_checks()?;
                todo.push(next);
            }
        }
    }
    Ok(seen.len())
}
