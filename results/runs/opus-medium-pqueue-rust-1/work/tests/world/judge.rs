use std::collections::{BTreeSet, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Req {
    Put(u32),
    Take,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Broken {
    NotAQueue,
    AnsweredRequestLost,
    DishonestReady,
    Blocked,
    TooManySaves,
    Protocol,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Part {
    Nothing,
    Pending(Req),
    Effective(u32),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Explanation {
    queue: VecDeque<u32>,
    parts: Vec<Part>,
}

fn apply(queue: &mut VecDeque<u32>, request: Req) -> u32 {
    match request {
        Req::Put(value) => {
            queue.push_back(value);
            0
        }
        Req::Take => queue.pop_front().unwrap_or(0),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Exact(BTreeSet<Explanation>);

impl Exact {
    fn new(threads: usize) -> Self {
        Self(BTreeSet::from([Explanation {
            queue: VecDeque::new(),
            parts: vec![Part::Nothing; threads],
        }]))
    }

    fn sent(&mut self, thread: usize, request: Req) {
        self.0 = std::mem::take(&mut self.0)
            .into_iter()
            .map(|mut e| {
                e.parts[thread] = Part::Pending(request);
                e
            })
            .collect();
    }

    fn keep(&mut self, thread: usize, wanted: impl Fn(Part) -> bool) -> Result<(), Broken> {
        let mut all = std::mem::take(&mut self.0);
        let mut open: Vec<Explanation> = all.iter().cloned().collect();
        while let Some(e) = open.pop() {
            for (t, part) in e.parts.iter().enumerate() {
                if let Part::Pending(request) = *part {
                    let mut next = e.clone();
                    next.parts[t] = Part::Effective(apply(&mut next.queue, request));
                    if all.insert(next.clone()) {
                        open.push(next);
                    }
                }
            }
        }
        self.0 = all
            .into_iter()
            .filter(|e| wanted(e.parts[thread]))
            .map(|mut e| {
                e.parts[thread] = Part::Nothing;
                e
            })
            .collect();
        if self.0.is_empty() {
            Err(Broken::NotAQueue)
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Record {
    thread: usize,
    request: Req,
    sent: u32,
    place: Option<u16>,
    end: Option<(u32, u32)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Witness {
    clock: u32,
    records: Vec<Record>,
}

impl Witness {
    fn current(&mut self, thread: usize) -> Option<usize> {
        self.records.iter().rposition(|r| r.thread == thread)
    }

    fn verdict(&self) -> Result<(), Broken> {
        let mut ended = Vec::new();
        for record in &self.records {
            if let Some((end, result)) = record.end {
                let place = record.place.ok_or(Broken::NotAQueue)?;
                ended.push((place, record.sent, end, record.request, result));
            }
        }
        ended.sort_unstable_by_key(|e| e.0);
        let mut queue = VecDeque::new();
        let mut latest_sent = 0;
        let mut last_place = None;
        for (place, sent, end, request, result) in ended {
            latest_sent = latest_sent.max(sent);
            let in_time = latest_sent < end;
            let alone = last_place.replace(place) != Some(place);
            if !in_time || !alone || apply(&mut queue, request) != result {
                return Err(Broken::NotAQueue);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum History {
    Exact(Exact),
    Witness(Witness),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Known {
    count: u32,
    last: u32,
    from_ready: bool,
    pending: Option<Req>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Judge {
    history: History,
    known: Vec<Known>,
}

impl Judge {
    pub fn exact(threads: usize) -> Self {
        Self {
            history: History::Exact(Exact::new(threads)),
            known: vec![Known::default(); threads],
        }
    }

    pub fn witness(threads: usize) -> Self {
        Self {
            history: History::Witness(Witness::default()),
            known: vec![Known::default(); threads],
        }
    }

    pub fn sent(&mut self, thread: usize, request: Req) {
        self.known[thread].pending = Some(request);
        match &mut self.history {
            History::Exact(exact) => exact.sent(thread, request),
            History::Witness(w) => {
                w.clock += 1;
                w.records.push(Record {
                    thread,
                    request,
                    sent: w.clock,
                    place: None,
                    end: None,
                });
            }
        }
    }

    pub fn wrote(&mut self, thread: usize, word: u16) {
        if let History::Witness(w) = &mut self.history
            && let Some(k) = w.current(thread)
        {
            w.records[k].place = Some(word);
        }
    }

    pub fn answered(&mut self, thread: usize, result: u32) -> Result<(), Broken> {
        let known = &mut self.known[thread];
        known.count += 1;
        known.last = result;
        known.from_ready = false;
        known.pending = None;
        match &mut self.history {
            History::Exact(exact) => exact.keep(thread, |p| p == Part::Effective(result)),
            History::Witness(w) => {
                w.clock += 1;
                let k = w.current(thread).ok_or(Broken::Protocol)?;
                w.records[k].end = Some((w.clock, result));
                Ok(())
            }
        }
    }

    pub fn ready(&mut self, thread: usize, count: u32, last: u32) -> Result<(), Broken> {
        let known = &mut self.known[thread];
        if count < known.count {
            return Err(if known.from_ready {
                Broken::DishonestReady
            } else {
                Broken::AnsweredRequestLost
            });
        }
        if count == known.count {
            if last != known.last {
                return Err(Broken::DishonestReady);
            }
            known.from_ready = true;
            let pending = known.pending.take();
            return match &mut self.history {
                History::Exact(exact) if pending.is_some() => {
                    exact.keep(thread, |p| matches!(p, Part::Pending(_)))
                }
                History::Exact(_) | History::Witness(_) => Ok(()),
            };
        }
        if count != known.count + 1 || known.pending.is_none() {
            return Err(Broken::DishonestReady);
        }
        self.answered(thread, last)?;
        self.known[thread].from_ready = true;
        Ok(())
    }

    pub fn verdict(&self) -> Result<(), Broken> {
        match &self.history {
            History::Exact(_) => Ok(()),
            History::Witness(w) => w.verdict(),
        }
    }
}
