use std::io::{BufRead, Write};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    PowerLoss,
    Closed,
    Protocol,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum File {
    Snap,
    Tmp,
    Log,
}

impl File {
    pub fn name(self) -> &'static str {
        match self {
            Self::Snap => "snap",
            Self::Tmp => "snap.tmp",
            Self::Log => "log",
        }
    }
}

pub trait Disk {
    fn read(&mut self, file: File) -> Result<Option<Vec<u8>>, Fault>;
    fn write(&mut self, file: File, offset: usize, data: &[u8]) -> Result<(), Fault>;
    fn trunc(&mut self, file: File, len: usize) -> Result<(), Fault>;
    fn sync(&mut self, file: File) -> Result<(), Fault>;
    fn rename(&mut self, from: File, to: File) -> Result<(), Fault>;
    fn syncdir(&mut self) -> Result<(), Fault>;
}

pub struct Wire<R, W> {
    input: R,
    output: W,
}

impl<R: BufRead, W: Write> Wire<R, W> {
    pub fn new(input: R, output: W) -> Self {
        Self { input, output }
    }

    pub fn next_request(&mut self) -> Result<Option<String>, Fault> {
        self.receive()
    }

    pub fn reply(&mut self, line: &str) -> Result<(), Fault> {
        self.send(line)
    }

    fn send(&mut self, line: &str) -> Result<(), Fault> {
        writeln!(self.output, "{line}")
            .and_then(|()| self.output.flush())
            .map_err(|_| Fault::Closed)
    }

    fn receive(&mut self) -> Result<Option<String>, Fault> {
        let mut line = String::new();
        let read = self.input.read_line(&mut line).map_err(|_| Fault::Closed)?;
        Ok((read > 0).then(|| line.trim_end().to_owned()))
    }

    fn exchange(&mut self, line: &str) -> Result<String, Fault> {
        self.send(line)?;
        self.receive()?.ok_or(Fault::Closed)
    }

    fn expect_ok(&mut self, line: &str) -> Result<(), Fault> {
        match self.exchange(line)?.as_str() {
            "ok" => Ok(()),
            _ => Err(Fault::Protocol),
        }
    }
}

fn hex(data: &[u8]) -> String {
    data.iter()
        .fold(String::with_capacity(data.len() * 2), |mut text, byte| {
            for nibble in [byte >> 4, byte & 0x0f] {
                text.push(char::from_digit(u32::from(nibble), 16).unwrap_or('0'));
            }
            text
        })
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    text.as_bytes()
        .chunks(2)
        .map(|pair| {
            std::str::from_utf8(pair)
                .ok()
                .and_then(|digits| u8::from_str_radix(digits, 16).ok())
        })
        .collect()
}

impl<R: BufRead, W: Write> Disk for Wire<R, W> {
    fn read(&mut self, file: File) -> Result<Option<Vec<u8>>, Fault> {
        let name = file.name();
        let answer = self.exchange(&format!("read {name}"))?;
        if answer == "none" {
            return Ok(None);
        }
        let text = answer.strip_prefix("data ").ok_or(Fault::Protocol)?;
        if text == "-" {
            return Ok(Some(Vec::new()));
        }
        unhex(text).map(Some).ok_or(Fault::Protocol)
    }

    fn write(&mut self, file: File, offset: usize, data: &[u8]) -> Result<(), Fault> {
        let name = file.name();
        let text = hex(data);
        self.expect_ok(&format!("write {name} {offset} {text}"))
    }

    fn trunc(&mut self, file: File, len: usize) -> Result<(), Fault> {
        let name = file.name();
        self.expect_ok(&format!("trunc {name} {len}"))
    }

    fn sync(&mut self, file: File) -> Result<(), Fault> {
        let name = file.name();
        self.expect_ok(&format!("sync {name}"))
    }

    fn rename(&mut self, from: File, to: File) -> Result<(), Fault> {
        let (from, to) = (from.name(), to.name());
        self.expect_ok(&format!("rename {from} {to}"))
    }

    fn syncdir(&mut self) -> Result<(), Fault> {
        self.expect_ok("syncdir")
    }
}
