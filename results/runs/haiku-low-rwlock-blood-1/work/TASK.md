# A reader-writer lock built on futexes

You write the lock itself. Many threads run your program, and they share only eight 32-bit words of memory.

## How your program is driven

Your program is one long-running process. It reads requests from stdin, one per line, and answers each request with exactly one line on stdout, flushed. Tokens are separated by single spaces. It exits when stdin closes.

- It must be deterministic. No clock, randomness, files, network, threads or environment variables.
- It must never crash, hang or print anything else on stdout.
- Input is always well formed.

## Requests

Each process is one thread. It receives `lock_read`, `unlock_read`, `lock_write` or `unlock_write`. A thread unlocks only what it holds, and never locks while it holds the lock. You then print one memory operation per line, until you print `done`.

| You print | You read back | Meaning |
|---|---|---|
| `load <w>` | `<value>` | Read word `w`, from 0 to 7 |
| `store <w> <v>` | `ok` | Write the word |
| `cas <w> <old> <new>` | `<seen>` | Write `new` if the word equals `old`. `seen` is the value before, so it worked if `seen` equals `old` |
| `add <w> <d>` | `<seen>` | Add `d`, wrapping at 2^32. `seen` is the value before |
| `wait <w> <v>` | `stale` or `woke` | If the word is not `v`, return `stale` at once. Otherwise sleep until woken. The check and falling asleep are one atomic step |
| `wake <w> <n>` | `<count>` | Wake up to `n` threads that sleep on word `w`. You can't choose which |
| `done` | the next request | The request is finished. After a lock request, the thread now holds the lock |

All words start at 0 and hold unsigned 32-bit values. Every operation is atomic, and all threads see operations in one order.

## The world

- Up to 8 threads. They can pause between any two steps, for any length of time, and then carry on. They never die.
- `wait` can return `woke` for no reason.
- A thread stops holding the lock at the moment it receives the unlock request.

## Rules

- **R1 Exclusion.** While a thread holds the lock for writing, no other thread holds it. Any number of threads can hold it for reading.
- **R2 Nobody sleeps forever.** If every thread that is awake has finished its requests and nobody holds the lock, then no thread is asleep.
- **R3 Readers share.** If no thread is inside `lock_write` or holds the lock for writing, `lock_read` finishes without waiting for any other thread.
- **R4 Writers go first.** If a writer is asleep inside `lock_write` at the moment another thread receives `lock_read`, that reader doesn't get the lock before some writer has got it.
- **R5 No busy waiting.** If other threads don't run, a thread finishes its request or falls asleep within 40 steps.
- **R6 Quiet when free.** If no other thread is inside a request or holds the lock, then locking and unlocking never use `wait` or `wake`.
