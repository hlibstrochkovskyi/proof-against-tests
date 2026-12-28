mod app;
mod collector;
mod wire;

use app::App;
pub use collector::Patience;

use collector::Collector;
use wire::{Answer, Input, Output};

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
enum Role {
    #[default]
    Unassigned,
    App(App),
    Collector(Collector),
    Halted,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Machine {
    patience: Patience,
    role: Role,
}

impl Default for Machine {
    fn default() -> Self {
        Self::new()
    }
}

impl Machine {
    pub fn new() -> Self {
        Self::with_patience(Patience::USUAL)
    }

    pub fn with_patience(patience: Patience) -> Self {
        Self {
            patience,
            role: Role::Unassigned,
        }
    }

    pub fn answer(&mut self, line: &str) -> String {
        if let Some(output) = Input::parse(line).and_then(|input| self.step(input)) {
            output.to_string()
        } else {
            self.role = Role::Halted;
            "halted".to_owned()
        }
    }

    fn step(&mut self, input: Input) -> Option<Output> {
        match &mut self.role {
            Role::Unassigned => {
                self.role = match input {
                    Input::BecomeApp(slot) => Role::App(App::new(slot)),
                    Input::BecomeCollector { last } => {
                        Role::Collector(Collector::new(last, self.patience))
                    }
                    Input::App(_) | Input::Rest | Input::Collect | Input::Ok | Input::Number(_) => {
                        return None;
                    }
                };
                Some(Output::Done(Answer::Plain))
            }
            Role::App(app) => app.step(input),
            Role::Collector(collector) => collector.step(input),
            Role::Halted => None,
        }
    }
}
