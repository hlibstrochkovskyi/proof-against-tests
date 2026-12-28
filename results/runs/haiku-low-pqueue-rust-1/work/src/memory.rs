pub const WORDS: u32 = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Word(pub(crate) u32);

impl Word {
    pub fn new(index: u32) -> Option<Self> {
        (index < WORDS).then_some(Self(index))
    }

    pub fn index(self) -> u32 {
        self.0
    }
}

pub trait Memory {
    fn load(&mut self, word: Word) -> u32;
    fn cas(&mut self, word: Word, old: u32, new: u32) -> u32;
    fn save(&mut self, word: Word);
}
