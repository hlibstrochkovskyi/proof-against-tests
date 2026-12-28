use std::io::Write;
use std::process::{Command, Stdio};

use solution::Machine;

fn talk(script: &[(&str, &str)]) {
    let mut machine = Machine::new();
    for &(line, answer) in script {
        assert_eq!(machine.answer(line), answer, "after {line:?}");
    }
}

#[test]
fn a_free_lock_is_taken_and_left_without_waiting() {
    talk(&[
        ("thread 1", "done"),
        ("lock_write", "load 0"),
        ("0", "cas 0 0 1"),
        ("0", "done"),
        ("unlock", "add 0 4294967295"),
        ("1", "done"),
        ("lock_read", "load 0"),
        ("0", "cas 0 0 2"),
        ("0", "done"),
        ("unlock", "add 0 4294967294"),
        ("2", "done"),
    ]);
}

#[test]
fn a_cancelled_waiter_removes_itself() {
    let queued = 1 | (10 << 7);
    let wait = format!("wait 0 {queued}");
    let join = format!("cas 0 1 {queued}");
    let leave = format!("cas 0 {queued} 1");
    let seen = queued.to_string();
    talk(&[
        ("thread 2", "done"),
        ("lock_write", "load 0"),
        ("1", &join),
        ("1", &wait),
        ("cancel", "load 0"),
        (&seen, &leave),
        (&seen, "gave_up"),
    ]);
}

#[test]
fn a_releaser_that_loses_the_hand_over_still_wakes_the_readers() {
    let queued_reader = 2 << 7;
    let held = (1 | queued_reader).to_string();
    let hand_over = format!("cas 0 {queued_reader} 4");
    talk(&[
        ("thread 1", "done"),
        ("lock_write", "load 0"),
        ("0", "cas 0 0 1"),
        ("0", "done"),
        ("unlock", "add 0 4294967295"),
        (&held, &hand_over),
        ("12", "wake 0 6"),
        ("0", "done"),
    ]);
}

#[test]
fn the_binary_answers_one_line_per_line() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_solution"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"thread 3\nlock_read\n0\n0\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "done\nload 0\ncas 0 0 8\ndone\n"
    );
}
