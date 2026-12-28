use std::io;

use solution::Machine;
use solution::disk::{Fault, Wire};

fn main() -> Result<(), Fault> {
    let mut wire = Wire::new(io::stdin().lock(), io::stdout().lock());
    let mut machine = Machine::new();
    while let Some(line) = wire.next_request()? {
        let reply = machine.answer(&line, &mut wire)?;
        wire.reply(&reply)?;
    }
    Ok(())
}
