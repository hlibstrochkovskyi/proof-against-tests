use solution::{Env, Field, Obj, Process, Request, Response, Value, Word};
use std::io::{self, BufRead, StdinLock, StdoutLock, Write};

struct Wire {
    input: StdinLock<'static>,
    output: StdoutLock<'static>,
}

impl Wire {
    fn line(&mut self) -> Option<String> {
        let mut text = String::new();
        match self.input.read_line(&mut text) {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(text.trim_end().to_owned()),
        }
    }

    fn send(&mut self, text: &str) {
        if writeln!(self.output, "{text}").is_err() || self.output.flush().is_err() {
            std::process::exit(1);
        }
    }

    fn exchange(&mut self, text: &str) -> String {
        self.send(text);
        self.line().unwrap_or_else(|| std::process::exit(0))
    }

    fn number(&mut self, text: &str) -> u32 {
        self.exchange(text).parse().unwrap_or(0)
    }

    fn value(&mut self, text: &str) -> Value {
        Obj::new(self.number(text))
    }
}

impl Env for Wire {
    fn load(&mut self, word: Word) -> u32 {
        self.number(&format!("load {}", word.number()))
    }

    fn store(&mut self, word: Word, value: u32) {
        self.exchange(&format!("store {} {value}", word.number()));
    }

    fn add(&mut self, word: Word, delta: u32) -> u32 {
        self.number(&format!("add {} {delta}", word.number()))
    }

    fn get(&mut self, obj: Obj, field: Field) -> Value {
        self.value(&format!("get {} {}", obj.number(), field_digit(field)))
    }

    fn put(&mut self, obj: Obj, field: Field, value: Value) {
        let value = value.map_or(0, Obj::number);
        self.exchange(&format!(
            "put {} {} {value}",
            obj.number(),
            field_digit(field)
        ));
    }

    fn take(&mut self) -> Obj {
        let number = self.number("take");
        Obj::new(number).unwrap_or_else(|| std::process::exit(1))
    }

    fn free(&mut self, obj: Obj) {
        self.exchange(&format!("free {}", obj.number()));
    }

    fn pause(&mut self) {
        self.exchange("pause");
    }
}

fn field_digit(field: Field) -> u32 {
    match field {
        Field::Zero => 0,
        Field::One => 1,
    }
}

fn main() {
    let mut wire = Wire {
        input: io::stdin().lock(),
        output: io::stdout().lock(),
    };
    let mut process = Process::new();
    while let Some(line) = wire.line() {
        let response = match Request::parse(&line) {
            Some(request) => process.handle(&mut wire, request),
            None => Response::Done,
        };
        wire.send(&response.to_string());
    }
}
