use std::io::{self, BufRead, Write};

use solution::{Address, Machine, Memory};

struct Port<'a, R: BufRead, W: Write> {
    input: &'a mut R,
    output: &'a mut W,
}

impl<R: BufRead, W: Write> Port<'_, R, W> {
    fn round_trip(&mut self, request: &str) -> String {
        let sent = writeln!(self.output, "{request}").and_then(|()| self.output.flush());
        if sent.is_err() {
            fail();
        }
        let mut reply = String::new();
        match self.input.read_line(&mut reply) {
            Ok(0) | Err(_) => fail(),
            Ok(_) => reply.trim().to_owned(),
        }
    }

    fn word(&mut self, request: &str) -> u32 {
        match self.round_trip(request).parse() {
            Ok(word) => word,
            Err(_) => fail(),
        }
    }
}

fn fail() -> ! {
    std::process::exit(1)
}

impl<R: BufRead, W: Write> Memory for Port<'_, R, W> {
    fn load(&mut self, at: Address) -> u32 {
        self.word(&format!("load {}", at.index()))
    }

    fn store(&mut self, at: Address, word: u32) {
        self.round_trip(&format!("store {} {word}", at.index()));
    }

    fn cas(&mut self, at: Address, expected: u32, new: u32) -> u32 {
        self.word(&format!("cas {} {expected} {new}", at.index()))
    }

    fn save(&mut self, at: Address) {
        self.round_trip(&format!("save {}", at.index()));
    }
}

fn main() -> io::Result<()> {
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let mut output = io::stdout().lock();
    let mut machine = Machine::new();
    let mut line = String::new();
    loop {
        line.clear();
        if input.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let mut port = Port {
            input: &mut input,
            output: &mut output,
        };
        let answer = machine.answer(&mut port, line.trim_end());
        writeln!(output, "{answer}")?;
        output.flush()?;
    }
}
