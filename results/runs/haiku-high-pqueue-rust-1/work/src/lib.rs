mod memory;
mod queue;
mod word;

pub use memory::{Address, Memory};

use word::{Done, Seq, ThreadId, Value};

const ERROR: &str = "error";

enum Request {
    Start(ThreadId),
    Put(Value),
    Take,
}

impl Request {
    fn parse(line: &str) -> Option<Self> {
        let mut parts = line.split_whitespace();
        match parts.next()? {
            "start" => {
                let id = ThreadId::new(parts.next()?.parse().ok()?)?;
                let _threads: u32 = parts.next()?.parse().ok()?;
                Some(Self::Start(id))
            }
            "put" => Some(Self::Put(Value::new(parts.next()?.parse().ok()?)?)),
            "take" => Some(Self::Take),
            _ => None,
        }
    }
}

#[derive(Debug, Default)]
pub struct Machine {
    thread: Option<(ThreadId, Done)>,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer<M: Memory>(&mut self, mem: &mut M, line: &str) -> String {
        match Request::parse(line) {
            Some(Request::Start(id)) => match queue::recover(mem, id) {
                Some(done) => {
                    self.thread = Some((id, done));
                    format!("ready {} {}", done.count, done.last)
                }
                None => ERROR.to_owned(),
            },
            Some(Request::Put(value)) => {
                let Some((id, state)) = self.thread else {
                    return ERROR.to_owned();
                };
                let Some(seq) = Seq::after(state.count) else {
                    return ERROR.to_owned();
                };
                if queue::put(mem, id, seq, value).is_none() {
                    return ERROR.to_owned();
                }
                let outcome = Done {
                    count: seq.raw(),
                    last: 0,
                };
                queue::record(mem, id, outcome);
                self.thread = Some((id, outcome));
                "done".to_owned()
            }
            Some(Request::Take) => {
                let Some((id, state)) = self.thread else {
                    return ERROR.to_owned();
                };
                let Some(seq) = Seq::after(state.count) else {
                    return ERROR.to_owned();
                };
                let Some(value) = queue::take(mem, id, seq) else {
                    return ERROR.to_owned();
                };
                let outcome = Done {
                    count: seq.raw(),
                    last: value,
                };
                queue::record(mem, id, outcome);
                self.thread = Some((id, outcome));
                format!("done {value}")
            }
            None => ERROR.to_owned(),
        }
    }
}
