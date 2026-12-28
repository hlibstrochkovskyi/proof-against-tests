# Method

## The two languages

| | Language | How the agent has to check its program |
|---|---|---|
| `rust` | Rust 2024, strict clippy, no `unwrap` | a simulated world with random schedules (proptest), at least 1000 cases per random test |
| `blood` | Blood 0.0.25 | the same kind of world, with every schedule inside chosen bounds visited by `verify` |

Both get the same task, the same [rules](arms/RULES.md), a working toy example, and a `check.sh` that must pass. In both, the agent has to show that every check can fail.

`arms/rust-model` is a third variant: Rust with the stateright model checker. It's ready to run, but not part of the current plan.

## The agents

Haiku 5.5, Sonnet 5.6 and Opus 5.6 run in Claude Code, Gemini 4 Neon and Gemini Helium in the Antigravity CLI, and GPT-6.3 Astra in Codex. The thinking levels are in [bench/plan.json](bench/plan.json).

Each agent works alone in a sandbox without network, with 2.5 GB of memory and 75 minutes. I throw a run away and repeat it if the agent used the web, saw this repository, or was answered by another model than the one I asked for. I also repeat it if my laptop ran low on memory and I had to stop one of its programs. After two such repeats, the third run counts. A run that was cut off by a restart of the laptop starts again from zero.

The hard tasks run on every model. The well-known ones turned out to be too easy to tell models apart, so only the cheapest models run them.

Three early runs used Opus 5.5. They are in [results/pilot](results/pilot) and don't count.

## The simulator

[judge](judge) is a deterministic simulator that the agents never see. It drives the compiled program through thousands of seeded runs, with real kills, lost and repeated messages, and a possible switch between threads at every step. One broken rule in one run fails the task. The judge keeps the shortest failure it saw.

`python3 -m judge.selftest` tests the judge itself. It runs a correct solution for every task, which must pass, and 7 to 12 planted bugs per task, which must all be caught.

After an agent stops, I keep only its source files. They are rebuilt in a clean folder with the original `check.sh`, and then judged.

`python3 -m bench.history` also rebuilds and judges snapshots taken every 15 seconds, to see when a program first became right.

## What a run leaves behind

Each folder in [results/runs](results/runs) holds one run:

| File | What it is |
|---|---|
| `work/` | what the agent handed in |
| `work/CLAIM.json` | which rules the agent called proved or tested, and the bugs it found |
| `judge.json` | the verdict, with the steps of a failure |
| `run.json` | time, tokens and settings |
| `transcript.jsonl.gz` | everything the agent did |

I removed private details of my laptop from the transcripts: the user name, names of other folders, installed plugins and plan usage. Everything else is as the agents wrote it.

## What I got wrong

The [results page](https://hlibstrochkovskyi.github.io/proof-against-tests/) lists my own mistakes, such as a simulator that was stricter than its task, and what I did about them.
