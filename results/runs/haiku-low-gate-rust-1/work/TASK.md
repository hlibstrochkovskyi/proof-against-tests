# A fair lock whose waiters may give up

You write the lock itself. Up to 6 threads run your program, and they share only eight 32-bit words of memory. A thread that waits can lose its patience at any time.

## How your program is driven

Your program is one long-running process. It reads requests from stdin, one per line, and answers each request with exactly one line on stdout, flushed. Tokens are separated by single spaces. It exits when stdin closes.

- It must be deterministic. No clock, randomness, files, network, threads or environment variables.
- It must never crash, hang or print anything else on stdout.
- Input is always well formed.

## Requests

Each process is one thread. Its first request is `thread <i>`, with `i` from 1 to 6, all different. After that it receives `lock_read`, `lock_write` or `unlock`. A thread never locks while it holds the lock, and only unlocks what it holds. You then print one memory operation per line, until you print your answer.

| You print | You read back | Meaning |
|---|---|---|
| `load <w>` | `<value>` | Read word `w`, from 0 to 7 |
| `store <w> <v>` | `ok` | Write the word |
| `cas <w> <old> <new>` | `<seen>` | Write `new` if the word equals `old`. `seen` is the value before, so it worked if `seen` equals `old` |
| `add <w> <d>` | `<seen>` | Add `d`, wrapping at 2^32. `seen` is the value before |
| `wait <w> <v>` | `stale`, `woke` or `cancel` | If the word is not `v`, return `stale` at once. Otherwise sleep until woken. The check and falling asleep are one atomic step |
| `wake <w> <n>` | `<count>` | Wake up to `n` threads that sleep on word `w`. You can't choose which |
| `done` | the next request | The request is finished. After a lock request, the thread now holds the lock |
| `gave_up` | the next request | Only after `cancel`: the thread stops waiting and doesn't hold the lock |

All words start at 0 and hold unsigned 32-bit values. Every operation is atomic, and all threads see operations in one order.

## The world

- Threads can pause between any two steps, for any length of time, and then carry on. They never die.
- `wait` can return `woke` for no reason.
- `wait` can return `cancel` to a sleeping thread at any time. The thread's user has lost patience. The request then ends with `done` or `gave_up`, whichever is true, and never uses `wait` again.
- A thread stops holding the lock at the moment it receives `unlock`.

## Rules

- **R1 Exclusion.** While a thread holds the lock for writing, no other thread holds it. Any number of threads can hold it for reading.
- **R2 Nobody sleeps without a reason.** Whenever every thread is either asleep or between two requests, at least one sleeping thread waits for a holder that conflicts with it. Two threads conflict if at least one of them writes.
- **R3 First come, first served.** If thread A is asleep in a lock request when thread B receives a conflicting lock request, B doesn't get the lock before A gets it or hears `cancel`.
- **R4 Readers share.** If no thread holds the lock for writing or is inside `lock_write`, `lock_read` finishes without waiting for any other thread.
- **R5 No busy waiting.** If other threads don't run, a thread finishes its request or falls asleep within 60 steps.
- **R6 Quiet when free.** If no other thread is inside a request or holds the lock, then locking and unlocking never use `wait` or `wake`.
