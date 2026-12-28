# Money transfers on a store that can only change one key at a time

You write the worker that moves money between accounts. The store has no transactions. Its only safe write is a compare-and-swap on a single key.

## How your program is driven

Your program is one long-running process. It reads requests from stdin, one per line, and answers each request with exactly one line on stdout, flushed. Tokens are separated by single spaces. It exits when stdin closes.

- It must be deterministic. No clock, randomness, files, network, threads or environment variables.
- It must never crash, hang or print anything else on stdout.
- Input is always well formed.

## Requests

`begin <id> <from> <to> <amount>` starts one transfer. You then talk to the store, one operation per line, until you send a reply.

| You print | You read back | Meaning |
|---|---|---|
| `get <key>` | `none` or `val <version> <value>` | Read a key |
| `cas <key> <version> <value>` | `ok` or `conflict` | Write if the key is still at `version`. Version `0` means the key must not exist |
| `del <key> <version>` | `ok` or `conflict` | Delete if the key is still at `version` |
| `reply done` or `reply rejected` | the next `begin` | Finish this transfer |

Every successful write gives the key a new version. A version number is never used twice, even after a delete. `<value>` is the rest of the line: printable ASCII, may contain spaces, not empty.

## Keys

- `acct:<name>` exists for every account before you start. Its value is the balance, a decimal integer. You may keep your own data after it: `<balance> <anything>`. Never create or delete an account.
- `xfer:<id>` is yours. Any format. These keys may stay forever.
- Use no other keys.

Transfer ids and account names are 1 to 8 letters or digits. `from` and `to` differ. Amounts are 1 to 10^9, balances stay below 10^15.

## The world

- Many workers run this program at the same time against the same store.
- A worker can pause between any two steps, for any length of time, and then carry on.
- A worker can die between any two steps. It loses its memory.
- The same transfer can be given to several workers at once, and to new workers later. It always has the same accounts and amount.
- A transfer that got no reply is always sent again later. Once any worker has replied, it may never be sent again.
- At most 8 transfers that touch the same account are waiting for a reply at any moment.

## Rules

- **R1 No overdraft.** An account value always starts with a balance of 0 or more.
- **R2 Exactly once.** When `done` is replied, the amount has left `from` once and reached `to` once, and nothing changes that later. A `rejected` transfer never moves money, not even later. While a transfer has no reply, its money may be in flight.
- **R3 One answer.** Every reply for the same id is the same.
- **R4 Fair rejection.** Reply `rejected` only if the balance of `from` was below the amount at some moment after the first `begin` of that transfer.
- **R5 Finishes.** A worker that runs while no other worker does replies within 200 steps.
- **R6 Bounded records.** An account value is never longer than 200 bytes, no matter how many transfers the account has seen.
