mod app;
mod collector;
mod protocol;

use app::App;
use collector::Collector;
use protocol::{Answer, Next, Reply, Request};

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
enum Role {
    #[default]
    Unassigned,
    App(App),
    Collector(Collector),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Machine {
    role: Role,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        let next = match &mut self.role {
            Role::Unassigned => {
                match Request::parse(line) {
                    Some(Request::App(slot)) => self.role = Role::App(App::new(slot)),
                    Some(Request::Collector(objects)) => {
                        self.role = Role::Collector(Collector::new(objects));
                    }
                    Some(
                        Request::Read(..)
                        | Request::Write(..)
                        | Request::New
                        | Request::Drop(_)
                        | Request::Rest
                        | Request::Collect,
                    )
                    | None => {}
                }
                Next::Done(Answer::Done)
            }
            Role::App(app) => {
                if app.is_busy() {
                    app.reply(Reply::parse(line))
                } else {
                    app.request(Request::parse(line))
                }
            }
            Role::Collector(collector) => {
                if collector.is_busy() {
                    collector.reply(Reply::parse(line))
                } else {
                    collector.request(Request::parse(line))
                }
            }
        };
        next.to_string()
    }
}
