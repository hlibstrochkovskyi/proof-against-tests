use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

#[test]
fn the_program_answers_each_line_with_one_flushed_line() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_solution"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    for (sent, expected) in [
        ("start 0 1", "load 0"),
        ("0", "save 0"),
        ("ok", "ready 0 0"),
        ("put 1000000", "load 0"),
        ("0", "cas 0 0 2148483648"),
        ("0", "save 0"),
        ("ok", "done"),
        ("take", "load 1"),
        ("0", "save 0"),
        ("ok", "cas 1 0 2147483648"),
        ("0", "save 1"),
        ("ok", "done 1000000"),
    ] {
        writeln!(input, "{sent}").unwrap();
        assert_eq!(output.next().unwrap().unwrap(), expected, "after {sent}");
    }
    drop(input);
    assert!(child.wait().unwrap().success());
    assert!(output.next().is_none());
}
