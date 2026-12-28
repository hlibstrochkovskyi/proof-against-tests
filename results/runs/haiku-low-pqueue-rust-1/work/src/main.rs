use std::io;

fn main() -> io::Result<()> {
    let mut wire = solution::Wire::new(io::stdin().lock(), io::stdout().lock());
    let mut machine = solution::Machine::new();
    while let Some(line) = wire.next_request()? {
        let answer = machine.answer(&mut wire, &line);
        wire.reply(&answer)?;
    }
    Ok(())
}
