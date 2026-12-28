use std::fmt::Debug;
use std::hash::Hash;

use solution::Machine;

pub trait Program: Clone + Debug + Eq + Hash {
    fn answer(&mut self, line: &str) -> String;
}

impl Program for Machine {
    fn answer(&mut self, line: &str) -> String {
        Machine::answer(self, line)
    }
}
