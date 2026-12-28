#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Machine {
    handled: u64,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, _line: &str) -> String {
        self.handled += 1;
        "-".to_owned()
    }
}
