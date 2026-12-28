mod log;
mod protocol;

use log::{Entry, Outcome, Replica, Request};
use protocol::{Input, Output};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Recovery {
    Scan,
    SaveLast,
    SealTail,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Work {
    Scan,
    SavePrevious,
    Append,
    SaveOwn(Outcome),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
enum State {
    #[default]
    Fresh,
    Recovering(Replica, Recovery),
    Idle(Replica),
    Working(Replica, Request, Work),
}

impl State {
    fn step(self, input: Input) -> (Self, Output) {
        match (self, input) {
            (_, Input::Start(me)) => Self::recover(Replica::new(me), Recovery::Scan),
            (Self::Idle(replica), Input::Request(request)) => {
                Self::work(replica, request, Work::Scan)
            }
            (Self::Recovering(mut replica, Recovery::Scan), Input::Word(word)) => {
                match Entry::decode(word) {
                    Some(entry) => {
                        replica.apply(entry);
                        Self::recover(replica, Recovery::Scan)
                    }
                    None => Self::recover(replica, Recovery::SaveLast),
                }
            }
            (Self::Recovering(replica, Recovery::SaveLast), Input::Saved) => {
                Self::recover(replica, Recovery::SealTail)
            }
            (Self::Recovering(replica, Recovery::SealTail), Input::Saved) => {
                let output = Output::Ready {
                    count: replica.my_count(),
                    last: replica.my_last(),
                };
                (Self::Idle(replica), output)
            }
            (Self::Working(mut replica, request, Work::Scan), Input::Word(word)) => {
                match Entry::decode(word) {
                    Some(entry) => {
                        replica.apply(entry);
                        Self::work(replica, request, Work::Scan)
                    }
                    None => Self::work(replica, request, Work::SavePrevious),
                }
            }
            (Self::Working(replica, request, Work::SavePrevious), Input::Saved) => {
                Self::work(replica, request, Work::Append)
            }
            (Self::Working(mut replica, request, Work::Append), Input::Word(seen)) => {
                if let Some(winner) = Entry::decode(seen) {
                    replica.apply(winner);
                    Self::work(replica, request, Work::Scan)
                } else {
                    let outcome = replica.apply(replica.entry(request));
                    Self::work(replica, request, Work::SaveOwn(outcome))
                }
            }
            (Self::Working(replica, _, Work::SaveOwn(outcome)), Input::Saved) => {
                (Self::Idle(replica), Output::Done(outcome))
            }
            (
                state @ (Self::Fresh | Self::Recovering(..) | Self::Idle(_) | Self::Working(..)),
                Input::Request(_) | Input::Saved | Input::Word(_),
            ) => (state, Output::Refused),
        }
    }

    fn recover(replica: Replica, recovery: Recovery) -> (Self, Output) {
        let (recovery, output) = match (recovery, replica.last_used()) {
            (Recovery::Scan, _) => (Recovery::Scan, Output::Load(replica.tail())),
            (Recovery::SaveLast, Some(last)) => (Recovery::SaveLast, Output::Save(last)),
            (Recovery::SaveLast, None) | (Recovery::SealTail, _) => {
                (Recovery::SealTail, Output::Save(replica.tail()))
            }
        };
        (Self::Recovering(replica, recovery), output)
    }

    fn work(replica: Replica, request: Request, work: Work) -> (Self, Output) {
        let append = Output::Append(replica.tail(), replica.entry(request));
        let (work, output) = match (work, replica.last_used()) {
            (Work::Scan, _) => (Work::Scan, Output::Load(replica.tail())),
            (Work::SavePrevious | Work::SaveOwn(_), Some(last)) => (work, Output::Save(last)),
            (Work::SavePrevious | Work::SaveOwn(_), None) | (Work::Append, _) => {
                (Work::Append, append)
            }
        };
        (Self::Working(replica, request, work), output)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Machine {
    state: State,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        let Some(input) = Input::parse(line) else {
            return Output::Refused.to_string();
        };
        let (state, output) = std::mem::take(&mut self.state).step(input);
        self.state = state;
        output.to_string()
    }
}
