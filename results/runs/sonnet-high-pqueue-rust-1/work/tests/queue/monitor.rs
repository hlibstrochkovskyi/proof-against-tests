use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Req {
    Put(u32),
    Take,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Open {
    Nothing,
    Waiting(Req),
    Happened(u32),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Config {
    queue: Vec<u32>,
    open: [Open; 4],
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Monitor {
    configs: BTreeSet<Config>,
}

impl Monitor {
    pub fn new() -> Self {
        let empty = Config {
            queue: Vec::new(),
            open: [Open::Nothing; 4],
        };
        Self {
            configs: BTreeSet::from([empty]),
        }
    }

    pub fn invoke(&mut self, thread: usize, req: Req) {
        self.configs = std::mem::take(&mut self.configs)
            .into_iter()
            .map(|mut config| {
                config.open[thread] = Open::Waiting(req);
                config
            })
            .collect();
    }

    fn closure(&self) -> BTreeSet<Config> {
        let mut all = self.configs.clone();
        let mut todo: Vec<Config> = all.iter().cloned().collect();
        while let Some(config) = todo.pop() {
            for thread in 0..4 {
                let Open::Waiting(req) = config.open[thread] else {
                    continue;
                };
                let mut next = config.clone();
                let result = match req {
                    Req::Put(value) => {
                        next.queue.push(value);
                        0
                    }
                    Req::Take if next.queue.is_empty() => 0,
                    Req::Take => next.queue.remove(0),
                };
                next.open[thread] = Open::Happened(result);
                if all.insert(next.clone()) {
                    todo.push(next);
                }
            }
        }
        all
    }

    fn settle(&mut self, thread: usize, keep: impl Fn(Open) -> bool) -> bool {
        self.configs = self
            .closure()
            .into_iter()
            .filter(|config| keep(config.open[thread]))
            .map(|mut config| {
                config.open[thread] = Open::Nothing;
                config
            })
            .collect();
        !self.configs.is_empty()
    }

    pub fn took_effect(&mut self, thread: usize, result: u32) -> bool {
        self.settle(thread, |open| open == Open::Happened(result))
    }

    pub fn never_happens(&mut self, thread: usize) -> bool {
        self.settle(thread, |open| matches!(open, Open::Waiting(_)))
    }
}
