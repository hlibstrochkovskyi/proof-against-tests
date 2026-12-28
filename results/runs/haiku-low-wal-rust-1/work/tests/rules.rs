mod support;

use proptest::prelude::*;
use proptest::test_runner::{TestCaseError, TestRunner};
use solution::Machine;
use solution::disk::Fault;
use std::collections::BTreeMap;
use support::Sim;

const KEYS: [&str; 6] = ["a", "b", "c", "k1", "zz", "12345678"];
const VALUES: [&str; 4] = ["x", "yy", "v1", "abcdefgh"];
const LIMIT_BYTES: usize = 4096;
const LIMIT_OPS: usize = 200;

type State = BTreeMap<String, String>;
type Change = Vec<(&'static str, Option<&'static str>)>;
type Plan<'a> = std::slice::Iter<'a, (u16, bool)>;

#[derive(Clone, Debug)]
enum Op {
    Put(usize, usize),
    Del(usize),
    Batch(Vec<(usize, Option<usize>)>),
    Get(usize),
}

#[derive(Clone, Debug)]
struct Script {
    ops: Vec<Op>,
    crashes: Vec<(u16, bool)>,
    seed: u64,
}

enum Cmd {
    Open,
    Get(&'static str),
    Change(Change),
}

impl Cmd {
    fn line(&self) -> String {
        match self {
            Self::Open => "open".to_owned(),
            Self::Get(key) => format!("get {key}"),
            Self::Change(entries) => match entries.as_slice() {
                [(key, Some(value))] => format!("put {key} {value}"),
                [(key, None)] => format!("del {key}"),
                _ => {
                    let mut line = format!("batch {}", entries.len());
                    for (key, value) in entries {
                        let text = value.unwrap_or("-");
                        push_pair(&mut line, key, text);
                    }
                    line
                }
            },
        }
    }
}

fn key(index: usize) -> &'static str {
    KEYS[index % KEYS.len()]
}

fn value(index: usize) -> &'static str {
    VALUES[index % VALUES.len()]
}

fn commands(ops: &[Op]) -> Vec<Cmd> {
    let mut out = vec![Cmd::Open];
    for op in ops {
        out.push(match op {
            Op::Put(k, v) => Cmd::Change(vec![(key(*k), Some(value(*v)))]),
            Op::Del(k) => Cmd::Change(vec![(key(*k), None)]),
            Op::Get(k) => Cmd::Get(key(*k)),
            Op::Batch(items) => {
                let mut seen = Vec::new();
                let mut change = Vec::new();
                for &(k, v) in items {
                    let name = key(k);
                    if !seen.contains(&name) {
                        seen.push(name);
                        change.push((name, v.map(value)));
                    }
                }
                Cmd::Change(change)
            }
        });
    }
    out
}

fn apply_change(state: &mut State, change: &Change) {
    for &(key, value) in change {
        match value {
            Some(value) => {
                state.insert(key.to_owned(), value.to_owned());
            }
            None => {
                state.remove(key);
            }
        }
    }
}

fn parse_get(reply: &str) -> Result<Option<String>, String> {
    if reply == "reply none" {
        Ok(None)
    } else if let Some(value) = reply.strip_prefix("reply val ") {
        Ok(Some(value.to_owned()))
    } else {
        Err(format!("bad get reply {reply:?}"))
    }
}

fn check(condition: bool, what: impl FnOnce() -> String) -> Result<(), String> {
    if condition { Ok(()) } else { Err(what()) }
}

fn check_limits(sim: &Sim, before: usize, line: &str) -> Result<(), String> {
    let used = sim.ops - before;
    check(used <= LIMIT_OPS, || {
        format!("{line} used {used} disk operations")
    })?;
    check(sim.total_bytes() <= LIMIT_BYTES, || {
        format!("{line} left {} bytes on disk", sim.total_bytes())
    })
}

fn arm(sim: &mut Sim, plan: &mut Plan<'_>) {
    let at = sim.ops;
    sim.crash_at = plan
        .next()
        .map(|&(gap, before)| (at + usize::from(gap), before));
}

fn reopen(sim: &mut Sim, plan: &mut Plan<'_>) -> Result<Machine, String> {
    loop {
        let mut machine = Machine::new();
        let before = sim.ops;
        match machine.answer("open", sim) {
            Ok(reply) => {
                check(reply == "reply ready", || format!("open replied {reply:?}"))?;
                check_limits(sim, before, "open")?;
                return Ok(machine);
            }
            Err(Fault::PowerLoss) => {
                sim.power_loss();
                arm(sim, plan);
            }
            Err(fault) => return Err(format!("open hit {fault:?}")),
        }
    }
}

fn observe(machine: &mut Machine, sim: &mut Sim, plan: &mut Plan<'_>) -> Result<State, String> {
    sim.crash_at = None;
    let mut observed = State::new();
    for name in KEYS {
        let reply = machine
            .answer(&format!("get {name}"), sim)
            .map_err(|fault| format!("observe hit {fault:?}"))?;
        if let Some(value) = parse_get(&reply)? {
            observed.insert(name.to_owned(), value);
        }
    }
    arm(sim, plan);
    Ok(observed)
}

fn settle(committed: &State, inflight: Option<&Change>, observed: State) -> Result<State, String> {
    if observed == *committed {
        return Ok(observed);
    }
    if let Some(change) = inflight {
        let mut after = committed.clone();
        apply_change(&mut after, change);
        if observed == after {
            return Ok(after);
        }
    }
    Err(format!(
        "after a power loss the store holds {observed:?}, expected {committed:?}"
    ))
}

fn run(script: &Script, sabotage: bool) -> Result<(), String> {
    let mut sim = Sim::new(script.seed);
    sim.sabotage_sync = sabotage;
    let mut plan = script.crashes.iter();
    arm(&mut sim, &mut plan);
    let commands = commands(&script.ops);
    let mut committed = State::new();
    let mut machine = Machine::new();
    let mut index = 0;
    while let Some(command) = commands.get(index) {
        let line = command.line();
        let before = sim.ops;
        match machine.answer(&line, &mut sim) {
            Ok(reply) => {
                check_limits(&sim, before, &line)?;
                match command {
                    Cmd::Open => {
                        check(reply == "reply ready", || format!("open replied {reply:?}"))?;
                    }
                    Cmd::Get(name) => {
                        let expected = committed.get(*name).cloned();
                        let got = parse_get(&reply)?;
                        check(got == expected, || {
                            format!("{line} replied {got:?}, expected {expected:?}")
                        })?;
                    }
                    Cmd::Change(change) => {
                        check(reply == "reply ok", || format!("{line} replied {reply:?}"))?;
                        apply_change(&mut committed, change);
                    }
                }
            }
            Err(Fault::PowerLoss) => {
                let inflight = match command {
                    Cmd::Change(change) => Some(change),
                    Cmd::Open | Cmd::Get(_) => None,
                };
                sim.power_loss();
                arm(&mut sim, &mut plan);
                machine = reopen(&mut sim, &mut plan)?;
                let observed = observe(&mut machine, &mut sim, &mut plan)?;
                committed = settle(&committed, inflight, observed)?;
            }
            Err(fault) => return Err(format!("{line} hit {fault:?}")),
        }
        index += 1;
    }
    Ok(())
}

fn script() -> impl Strategy<Value = Script> {
    let key = 0..KEYS.len();
    let val = 0..VALUES.len();
    let op = prop_oneof![
        (key.clone(), val.clone()).prop_map(|(k, v)| Op::Put(k, v)),
        key.clone().prop_map(Op::Del),
        prop::collection::vec((key.clone(), prop::option::of(val.clone())), 1..=6)
            .prop_map(Op::Batch),
        key.prop_map(Op::Get),
    ];
    (
        prop::collection::vec(op, 0..80),
        prop::collection::vec((1u16..300, any::<bool>()), 0..60),
        any::<u64>(),
    )
        .prop_map(|(ops, crashes, seed)| Script { ops, crashes, seed })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn power_loss_keeps_every_rule(script in script()) {
        run(&script, false).map_err(TestCaseError::fail)?;
    }
}

#[test]
fn a_disk_that_ignores_sync_is_caught() {
    let config = ProptestConfig {
        failure_persistence: None,
        ..ProptestConfig::with_cases(1000)
    };
    let mut runner = TestRunner::new(config);
    let outcome = runner.run(&script(), |script| {
        run(&script, true).map_err(TestCaseError::fail)
    });
    assert!(outcome.is_err(), "the planted missing sync went unnoticed");
}

#[test]
fn five_hundred_batches_write_at_most_128_bytes_each() {
    let mut sim = Sim::new(7);
    let mut machine = Machine::new();
    assert_eq!(
        machine.answer("open", &mut sim),
        Ok("reply ready".to_owned())
    );
    for round in 0..500usize {
        let mut line = String::from("batch 6");
        for step in 0..6usize {
            let slot = (round * 7 + step * 3) % 20;
            let text = if step % 3 == 0 {
                "-".to_owned()
            } else {
                format!("v{:07}", round % 10_000_000)
            };
            let key = format!("k{slot:07}");
            push_pair(&mut line, &key, &text);
        }
        assert_eq!(machine.answer(&line, &mut sim), Ok("reply ok".to_owned()));
        assert!(sim.total_bytes() <= LIMIT_BYTES);
    }
    assert!(
        sim.written <= 500 * 128,
        "wrote {} bytes for 500 batches",
        sim.written
    );
}

fn push_pair(line: &mut String, key: &str, text: &str) {
    line.push(' ');
    line.push_str(key);
    line.push(' ');
    line.push_str(text);
}
