use std::io::{self, BufRead, Write};

fn main() -> io::Result<()> {
    let mut machine = solution::Machine::new();
    let mut output = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        writeln!(output, "{}", machine.answer(&line?))?;
        output.flush()?;
    }
    Ok(())
}
