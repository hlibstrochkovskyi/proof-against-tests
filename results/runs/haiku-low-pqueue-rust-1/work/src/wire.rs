use crate::memory::{Memory, Word};
use std::io::{self, BufRead, Write};

pub struct Wire<R, W> {
    input: R,
    output: W,
}

impl<R: BufRead, W: Write> Wire<R, W> {
    pub fn new(input: R, output: W) -> Self {
        Self { input, output }
    }

    pub fn next_request(&mut self) -> io::Result<Option<String>> {
        let mut line = String::new();
        if self.input.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        Ok(Some(line.trim_end().to_owned()))
    }

    pub fn reply(&mut self, text: &str) -> io::Result<()> {
        writeln!(self.output, "{text}")?;
        self.output.flush()
    }

    fn exchange(&mut self, request: &str) -> String {
        if self.reply(request).is_err() {
            std::process::exit(1)
        }
        let mut answer = String::new();
        match self.input.read_line(&mut answer) {
            Ok(read) if read > 0 => answer.trim_end().to_owned(),
            _ => std::process::exit(1),
        }
    }

    fn number(&mut self, request: &str) -> u32 {
        self.exchange(request)
            .parse()
            .unwrap_or_else(|_| std::process::exit(1))
    }
}

impl<R: BufRead, W: Write> Memory for Wire<R, W> {
    fn load(&mut self, word: Word) -> u32 {
        let index = word.index();
        self.number(&format!("load {index}"))
    }

    fn cas(&mut self, word: Word, old: u32, new: u32) -> u32 {
        let index = word.index();
        self.number(&format!("cas {index} {old} {new}"))
    }

    fn save(&mut self, word: Word) {
        let index = word.index();
        self.exchange(&format!("save {index}"));
    }
}
