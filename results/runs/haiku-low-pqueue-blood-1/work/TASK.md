# A queue that survives power loss

You write a first-in, first-out queue in persistent memory. Up to 4 threads use it at the same time, nobody may ever block another thread, and the power can fail between any two steps.

## How your program is driven

Your program is one long-running process. It reads requests from stdin, one per line, and answers each request with exactly one line on stdout, flushed. Tokens are separated by single spaces. It exits when stdin closes.

- It must be deterministic. No clock, randomness, files, network, threads or environment variables.
- It must never crash, hang or print anything else on stdout.
- Input is always well formed.

## The memory

There are 1024 shared words, numbered from 0. They hold unsigned 32-bit values and start at 0. Writes land in a cache first. `save` makes a word safe.

When the power fails, all threads die at once. Each word then holds either its value at its last `save`, or any one of the values it got after that. Every word goes its own way. A word that was never saved can fall back to 0. When the power is back, all threads start again with this memory.

## Requests

Each process is one thread.

| Request | Answer | Meaning |
|---|---|---|
| `start <i> <n>` | `ready <k> <r>` | The first request of every process, also after a power loss. You are thread `i` of `n` |
| `put <v>` | `done` | Append `v`, from 1 to 1000000 |
| `take` | `done <v>` | Remove the oldest value and return it, or 0 if the queue is empty |

`ready` tells what became of the past. `k` is how many `put` and `take` requests of this thread have taken effect since the very beginning. `r` is what the last of them returned: the value for a `take`, 0 for a `put`, and 0 if there was none. A request that the power loss interrupted either took effect completely, and `k` counts it, or it never does.

A thread gets at most 40 `put` and `take` requests in its whole life. Before you answer, you print one operation per line:

| You print | You read back | Meaning |
|---|---|---|
| `load <w>` | `<value>` | Read word `w` |
| `store <w> <v>` | `ok` | Write the word |
| `cas <w> <old> <new>` | `<seen>` | Write `new` if the word equals `old`. `seen` is the value before |
| `add <w> <d>` | `<seen>` | Add `d`, wrapping at 2^32. `seen` is the value before |
| `save <w>` | `ok` | The value that the word has right now is safe |

## The world

- Every operation is atomic, and all threads see operations in one order.
- Threads can stop between any two steps, for any length of time, and then carry on.
- The power can fail at any moment, also during `start`, and any number of times.
- Threads come back in any order. Some may work already while others haven't started.

## Rules

- **R1 A real queue.** The requests that took effect can be put in one order that explains all answers of a first-in, first-out queue. Each request has its place between the moment it was received and the moment it was answered. For an interrupted request, `ready` counts as its answer.
- **R2 Nothing is lost.** A request that was answered has taken effect forever, and the queue stays correct after every power loss.
- **R3 Honest restarts.** `ready` tells the truth.
- **R4 Nobody blocks.** While all other threads stand still, wherever they are, a thread finishes any request within 3000 steps.
- **R5 Few saves.** While all other threads stand still, a `put` or `take` uses `save` at most 10 times.
