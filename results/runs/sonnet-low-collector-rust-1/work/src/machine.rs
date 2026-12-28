use crate::app::{self, App};
use crate::collector::Collector;
use crate::types::{Answer, AppId, Field, Obj, Step};

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
enum Role {
    #[default]
    Unknown,
    App(App),
    Collector(Collector),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Machine {
    role: Role,
}

#[derive(Clone, Copy)]
enum Request {
    BecomeApp(AppId),
    BecomeCollector(u8),
    App(app::Request),
    Collect,
}

fn number(token: &str) -> Option<u32> {
    token.parse().ok()
}

fn object(token: &str) -> Option<Obj> {
    number(token).and_then(Obj::new)
}

fn field(token: &str) -> Option<Field> {
    match token {
        "0" => Some(Field::Zero),
        "1" => Some(Field::One),
        _ => None,
    }
}

fn parse(line: &str) -> Option<Request> {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    Some(match *tokens.as_slice() {
        ["app", id, _, _] => Request::BecomeApp(number(id).and_then(AppId::new)?),
        ["collector", _, objects] => Request::BecomeCollector(objects.parse().ok()?),
        ["read", o, f] => Request::App(app::Request::Read(object(o)?, field(f)?)),
        ["write", o, f, v] => {
            let value = match number(v)? {
                0 => None,
                n => Some(Obj::new(n)?),
            };
            Request::App(app::Request::Write(object(o)?, field(f)?, value))
        }
        ["new"] => Request::App(app::Request::New),
        ["drop", o] => Request::App(app::Request::Drop(object(o)?)),
        ["rest"] => Request::App(app::Request::Rest),
        ["collect"] => Request::Collect,
        _ => return None,
    })
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        match self.step(line) {
            Step::Do(op) => op.to_string(),
            Step::Done(Answer::Nothing) => "done".to_owned(),
            Step::Done(Answer::Reference(value)) => {
                format!("done {}", value.map_or(0, Obj::number))
            }
        }
    }

    fn step(&mut self, line: &str) -> Step {
        let reply = || number(line).unwrap_or(0);
        match &mut self.role {
            Role::App(app) if !app.is_idle() => return app.resume(reply()),
            Role::Collector(collector) if !collector.is_idle() => {
                return collector.resume(reply());
            }
            Role::Unknown | Role::App(_) | Role::Collector(_) => {}
        }
        match (parse(line), &mut self.role) {
            (Some(Request::BecomeApp(id)), _) => self.role = Role::App(App::new(id)),
            (Some(Request::BecomeCollector(objects)), _) => {
                self.role = Role::Collector(Collector::new(objects));
            }
            (Some(Request::App(request)), Role::App(app)) => return app.start(request),
            (Some(Request::Collect), Role::Collector(collector)) => return collector.start(),
            (Some(Request::App(_) | Request::Collect) | None, _) => {}
        }
        Step::Done(Answer::Nothing)
    }
}
