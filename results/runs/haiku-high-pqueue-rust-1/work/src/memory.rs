pub const SLOTS: u32 = 256;
pub const THREADS: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Address(u32);

impl Address {
    pub fn index(self) -> u32 {
        self.0
    }
}

pub(crate) fn slot(position: u32) -> Address {
    Address(position)
}

pub(crate) fn claim(position: u32) -> Address {
    Address(SLOTS + position)
}

pub(crate) fn done(thread: u32) -> Address {
    Address(2 * SLOTS + thread)
}

pub(crate) fn intent(thread: u32) -> Address {
    Address(2 * SLOTS + THREADS + thread)
}

pub trait Memory {
    fn load(&mut self, at: Address) -> u32;
    fn store(&mut self, at: Address, word: u32);
    fn cas(&mut self, at: Address, expected: u32, new: u32) -> u32;
    fn save(&mut self, at: Address);
}
