# A garbage collector that runs while the program runs

You write the memory manager of a language. App threads change the heap all the time, and one collector thread finds and frees what they no longer need. Nobody ever stops the world.

## How your program is driven

Your program is one long-running process. It reads requests from stdin, one per line, and answers each request with exactly one line on stdout, flushed. Tokens are separated by single spaces. It exits when stdin closes.

- It must be deterministic. No clock, randomness, files, network, threads or environment variables.
- It must never crash, hang or print anything else on stdout.
- Input is always well formed.

## The heap

Objects are numbered from 1. Each has two fields, 0 and 1, that hold an object or 0. Next to the heap there are 128 shared words for your own use, numbered from 0. They hold unsigned 32-bit values and start at 0.

An app thread **holds** object 1 at all times. It also holds every object it got as the answer to `read` or `new`, until it receives `drop` for it. Getting an object twice doesn't count twice. An app thread never holds more than 6 objects.

- An object is **live** if some app thread holds it, or if a field of a live object holds it.
- An object is **garbage** if it is not free, not live, and would not become live if every object that an unfinished request has seen were held.

At the start, object 1 exists with empty fields, and all other objects are free.

## Requests

Each process is one thread. Its first request tells what it is.

| Request | Answer | Meaning |
|---|---|---|
| `app <i> <apps> <objects>` | `done` | You are app thread `i` of `apps` (1 to 4), and there are `objects` objects (4 to 16) |
| `collector <apps> <objects>` | `done` | You are the collector |
| `read <o> <f>` | `done <v>` | App: read field `f` of `o`, which this thread holds |
| `write <o> <f> <v>` | `done` | App: write `v` into the field. This thread holds `o`, and `v` is 0 or an object it holds |
| `new` | `done <o>` | App: get a free object |
| `drop <o>` | `done` | App: this thread no longer holds `o` |
| `rest` | `done` | App: nothing to do. Threads without work still get this from time to time |
| `collect` | `done` | Collector: run one collection |

Before you answer a request, you print one operation per line:

| You print | You read back | Meaning |
|---|---|---|
| `load <w>` | `<value>` | Read word `w` |
| `store <w> <v>` | `ok` | Write the word |
| `cas <w> <old> <new>` | `<seen>` | Write `new` if the word equals `old`. `seen` is the value before |
| `add <w> <d>` | `<seen>` | Add `d`, wrapping at 2^32. `seen` is the value before |
| `get <o> <f>` | `<v>` | Read a field |
| `put <o> <f> <v>` | `ok` | Write a field |
| `swap <o> <f> <old> <new>` | `<seen>` | Write `new` if the field equals `old`. `seen` is the value before |
| `take` | `<o>` | Only during `new`: get a free object. Its fields are empty. There is always one |
| `free <o>` | `ok` | Only the collector: the object is free, and its fields become empty |
| `pause` | `ok` | Only the collector: let the others run. Use it whenever you wait for them |

## The world

- Every operation is atomic, and all threads see operations in one order.
- Threads can stop between any two steps, for any length of time, and then carry on. They never die.
- The other threads may stand still until the collector uses `pause`.

## Rules

- **R1 Live objects stay.** `free` is never used on a live object or a free one. `read` and `new` never answer with an object that was freed since the request saw it.
- **R2 Garbage goes.** What is garbage when a `collect` begins is free when the `collect` after that one has finished.
- **R3 Honest fields.** `read` answers with a value that the field had at some moment during the request. `write` writes its value into its field exactly once. Fields don't change in any other way.
- **R4 Apps never wait.** An app thread finishes every request within 40 of its own steps, whatever the other threads do.
- **R5 Collections end.** If all threads take turns, `collect` finishes within 4000 of its own steps, however busy the app threads are. It never takes more than 1500 steps without a `pause`.
