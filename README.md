# Proof against tests

AI agents write more and more of our code. Does that code get safer when the agent has to prove it?

To find out, six models write the same hard programs twice: once in Rust with tests, and once in [Blood](https://github.com/anomalyco/blood) with proofs. Then a hidden simulator tries to break every program.

**[See the results](https://hlibstrochkovskyi.github.io/proof-against-tests/)**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="report/idea-dark.svg">
  <img src="report/idea-light.svg" alt="Two trees show every way a program can run. Tests follow three branches and miss the bug. A proof follows all of them and finds it." width="660">
</picture>

## What a proof gives you

Two threads add 1 to the same counter. Each one reads the counter, then writes back what it read plus 1. The counter should end at 2.

This can happen in six orders. Say your test happens to run the first and the last one:

| Order | Counter | Test | Proof |
|---|:---:|:---:|:---:|
| A reads, A writes, B reads, B writes | 2 | ✓ | ✓ |
| A reads, B reads, A writes, B writes | **1** | never ran | **✗** |
| A reads, B reads, B writes, A writes | **1** | never ran | **✗** |
| B reads, A reads, A writes, B writes | **1** | never ran | **✗** |
| B reads, A reads, B writes, A writes | **1** | never ran | **✗** |
| B reads, B writes, A reads, A writes | 2 | ✓ | ✓ |

**The test passes, and the bug ships.** It could run a thousand times and still miss the four bad orders.

**The proof goes through every row.** Blood finds the bug and shows how to get there:

```text
VIOLATED both adds count: an add was lost
    1. A reads the counter
    2. B reads the counter
    3. A writes back what it read, plus 1
    4. B writes back what it read, plus 1
```

Let each thread add in a single step instead, and Blood answers `PROVED in all 4 states`. To try it yourself, run `blood test --show-output` in the [example](example) folder.

With six orders you can check by eye. Three threads with ten steps each have over 5 trillion. Tests see a tiny part of those. A proof can often still cover them all, because many orders lead to the same state.

| | Tests | Proof |
|---|---|---|
| What it tries | some cases | every case, up to a limit you set |
| If it passes | nothing broke this time | nothing can break within the limit |
| What it can miss | a rare case nobody tried | anything past the limit, like a third thread |

This kind of proof is called model checking.

## Two examples from the runs

**The proof helped.** Haiku 5.5 wrote a fair lock. In Blood, the checker found a way for a writer to get the lock while others were still reading. Haiku fixed it, and the simulator couldn't break the result. The Rust version passed all of its own tests and still broke: a thread that came later got the lock first.

**The proof didn't help.** Gemini 4 Neon wrote a queue that survives power loss. In Blood, it proved every rule for two threads with one request each. The simulator let one thread fall far behind, and a rule broke. The Rust version, with only tests, held.

## Results so far

<!-- numbers -->
59 of 108 runs are done, and the rest are still running. On the hard tasks, 15 pairs are complete. A pair is the same model on the same task, once in each language.

| Both hold | Only Rust holds | Only Blood holds | Both break |
|:---:|:---:|:---:|:---:|
| 9 | 3 | 1 | 2 |
<!-- end -->

That's too few to call a winner. The [results page](https://hlibstrochkovskyi.github.io/proof-against-tests/) shows every run, with the steps that broke it.

## How it works

1. An agent gets a task, strict rules and a small working example. It works alone, without internet access.
2. It writes the program and checks it: with random tests in Rust, with proofs in Blood.
3. The simulator runs the program thousands of times. It pauses threads at the worst moment, cuts the power and loses messages. One broken rule, and the program has failed.
4. We compare what held, how long it took and what it cost.

The simulator gets tested too. It has to accept our own correct solutions and catch every bug we planted. [METHOD.md](METHOD.md) has the details.

## The tasks

All models get the three hard ones:

| Task | What makes it hard |
|---|---|
| [Garbage collector](tasks/collector/TASK.md) | The program keeps changing the memory while it's being cleaned |
| [Fair lock](tasks/gate/TASK.md) | A waiting thread may give up at any moment |
| [Lasting queue](tasks/pqueue/TASK.md) | The power can fail between any two steps |

The cheapest models also get six well-known ones: [money transfers](tasks/transfer/TASK.md), a [reader-writer lock](tasks/rwlock/TASK.md), [crash-safe storage](tasks/wal/TASK.md), a [replicated log](tasks/replog/TASK.md), [trip booking](tasks/saga/TASK.md) and a [matching engine](tasks/orderbook/TASK.md).

## What's in here

| Folder | What you find there |
|---|---|
| [tasks](tasks) | What the agents have to build |
| [arms](arms) | The rules, and a starter project for each language |
| [judge](judge) | The simulator, our correct solutions and the planted bugs |
| [bench](bench) | The code that runs the agents |
| [results/runs](results/runs) | Every program, everything its agent did, and the verdict |
| [report](report) | The results page |

## Run it yourself

You need Linux with systemd and bubblewrap, Rust, and the command-line agents you want to test, signed in.

```sh
./bench/setup.sh             # download Blood and the Rust packages
python3 -m judge.selftest    # check the simulator itself
./bench/launch.sh --jobs 2   # run the agents listed in bench/plan.json
python3 -m bench.collect     # gather the results
python3 report/build.py      # build the results page
```

## Keep in mind

- Each combination runs once. Trust the totals, not a single result.
- Blood is an early pre-alpha, first released on 22 December 2026. The models have seen years of Rust and almost no Blood.
- Blood and Rust differ in both the language and the way of checking. A difference can come from either.
- This benchmark was built with Claude Code, and three of the six models are Claude models.
