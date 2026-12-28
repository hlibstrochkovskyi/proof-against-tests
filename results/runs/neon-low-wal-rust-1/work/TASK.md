# A key-value store that survives power loss

You write a small database on a disk that lies. Power can fail at any moment, and the disk keeps only part of what you wrote.

## How your program is driven

Your program is one long-running process. It reads requests from stdin, one per line, and answers each request with exactly one line on stdout, flushed. Tokens are separated by single spaces. It exits when stdin closes.

- It must be deterministic. No clock, randomness, files, network, threads or environment variables.
- It must never crash, hang or print anything else on stdout.
- Input is always well formed.

## Requests

After every start, the first request is `open`. Finish it with `reply ready`. Then come any number of these:

| Request | Final answer |
|---|---|
| `put <key> <value>` | `reply ok` |
| `del <key>` | `reply ok`, also when the key isn't there |
| `batch <n> <key> <value> ...` | `reply ok`. `n` pairs with different keys, 1 to 6. The value `-` deletes the key |
| `get <key>` | `reply val <value>` or `reply none` |

Keys and values are 1 to 8 lower-case letters or digits. At most 20 keys exist at once.

Before the final answer you can use the disk, one operation per line:

| You print | You read back | Meaning |
|---|---|---|
| `read <file>` | `none` or `data <hex>` | Whole content. An empty file gives `data -` |
| `write <file> <offset> <hex>` | `ok` | Creates the file if needed. A gap is filled with zeros |
| `trunc <file> <length>` | `ok` | Cuts or extends with zeros. Creates the file if needed |
| `sync <file>` | `ok` | Makes the content and length of this file durable |
| `rename <from> <to>` | `ok` | Replaces `to` if it exists. `from` must exist |
| `unlink <file>` | `ok` | Removes the name. It must exist |
| `syncdir` | `ok` | Makes all file names durable: creations, renames and removals |

File names are 1 to 12 lower-case letters, digits, dots or dashes.

## What a power loss does

The process dies between two steps. Then:

- **Content.** Everything up to the last `sync` of a file is kept. Later changes are kept in part: each block of 4 bytes, aligned to 4, holds any of the versions it had since that `sync`, and each block decides on its own. The length is any of the lengths the file had since that `sync`, or any number between them. Bytes that were never written read as zero.
- **Names.** Creations, renames and removals since the last `syncdir` are kept in order up to some point, and lost after it. A synced file whose name was lost is gone.
- What is on the disk after a power loss is durable.

Power can also fail while `open` is running.

## Rules

- **R1 Durable.** A change that was answered with `reply ok` survives every later power loss.
- **R2 All or nothing.** A change without an answer is afterwards either completely there or completely missing. This includes a whole `batch`.
- **R3 Correct answers.** `get` returns the current value. Old values and values that were never written don't appear.
- **R4 Stable.** Once `open` has answered `reply ready`, another power loss doesn't change the content.
- **R5 Bounded space.** At every reply, all files together have at most 4096 bytes.
- **R6 Bounded writing.** Over 500 changes in a row, you write on average at most 128 bytes per change.
- **R7 Always recovers.** Every request finishes within 200 disk operations, and `open` works after any power loss.
