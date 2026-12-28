# Booking a trip across three services that may not answer

You write the coordinator of one booking: a hotel, a flight and a card payment. Either all three happen or none. The network loses and delays messages, and your own process crashes.

## How your program is driven

Your program is one long-running process. It reads requests from stdin, one per line, and answers each request with exactly one line on stdout, flushed. Tokens are separated by single spaces. It exits when stdin closes.

- It must be deterministic. No clock, randomness, files, network, threads or environment variables.
- It must never crash, hang or print anything else on stdout.
- Input is always well formed.

## Requests

You answer every request with a list of actions, joined by `;` without spaces around it, or with `-` for no action.

| Request | Meaning |
|---|---|
| `start <blob>` | First request after every start. `blob` is what you persisted last, or `-` for a new booking |
| `timer` | Some time has passed. This is your only chance to retry |
| `recv <service> <op> <result>` | A service answered one of your messages |
| `abort` | The customer doesn't want the trip any more |

| Action | Meaning |
|---|---|
| `send <service> <op>` | Send a message to a service |
| `persist <blob>` | Replace your durable state. It is atomic and durable at once. 1 to 1000 characters from `A-Z a-z 0-9 _ : , . = / + -` |
| `finish booked` or `finish failed` | The final result. You may repeat it after a restart |

## The services

`hotel` and `flight` know the operations `take` and `undo`. `card` knows the same two: `take` charges the money and `undo` pays it back. Each service starts in the state `new`.

| Message | In state `new` | In `held` | In `refused` | In `undone` |
|---|---|---|---|---|
| `take` | goes to `held` or `refused`, the service decides, and answers `held` or `refused` | answers `held` | answers `refused` | answers `undone` |
| `undo` | **stays `new`**, answers `unknown` | goes to `undone`, answers `undone` | answers `refused` | answers `undone` |

## The world

- Every message, in both directions, can be lost, delayed for any time, delivered twice and in any order. A message can arrive long after you sent it, even after `finish`.
- Actions run in the order you print them. You can crash between any two of them: the earlier ones happened, the later ones didn't.
- A crash loses everything except your last `persist`.
- `abort` can come at any time, more than once, or never. A customer who got no reaction because you crashed doesn't repeat it.

## Rules

- **R1 Booked means booked.** After `finish booked`, all three services are `held`, and stay so forever.
- **R2 Failed means nothing.** After `finish failed`, no service is `held`, and none ever becomes `held` again, whatever messages are still on their way.
- **R3 Pay last.** Send `card take` only when hotel and flight are both `held`.
- **R4 Listen to the customer.** If you handled `abort` before you ever sent `card take`, the result is `failed`. "Handled" means you didn't crash while printing the answer to it. A later `abort` may be ignored or obeyed.
- **R5 No excuses.** If no service refuses and nobody aborts, the result is `booked`.
- **R6 One result.** All `finish` actions of a booking say the same.
- **R7 Finishes.** Once crashes and losses stop, you finish within 40 timers.
