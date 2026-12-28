# A replicated log that never disagrees

You write one node of a cluster. The nodes agree on one growing list of values, although messages get lost and nodes crash. The message format and the algorithm are your choice.

## How your program is driven

Your program is one long-running process. It reads requests from stdin, one per line, and answers each request with exactly one line on stdout, flushed. Tokens are separated by single spaces. It exits when stdin closes.

- It must be deterministic. No clock, randomness, files, network, threads or environment variables.
- It must never crash, hang or print anything else on stdout.
- Input is always well formed.

## Requests

You answer every request with a list of actions, joined by `;` without spaces around it, or with `-` for no action.

| Request | Meaning |
|---|---|
| `start <me> <n> <blob>` | First request after every start. You are node `me` of `n` nodes, numbered from 1. `n` is 3 or 5. `blob` is what you persisted last, or `-` |
| `timeout` | Your election timer fired: you have not heard from a leader for a while |
| `beat` | Your heartbeat timer fired. It fires on every node, leader or not |
| `recv <from> <payload>` | A message from another node |
| `propose <value>` | A client wants to add this value. Values are 1 to 6 letters or digits, and every value is proposed to a node at most once |

| Action | Meaning |
|---|---|
| `send <to> <payload>` | Send a message to another node |
| `persist <blob>` | Replace your durable state. It is atomic and durable at once |
| `commit <value>` | Apply the next value of the list on this node |
| `accept` | Answer to `propose`: this node takes the value. It may still get lost if the node loses its leadership |
| `refuse` | Answer to `propose`: this node doesn't take the value, and nothing happens with it |

Payloads and blobs are 1 to 100000 characters from `A-Z a-z 0-9 _ : , . = / + -`. Every `propose` is answered with exactly one `accept` or `refuse` among its actions.

The same value can be proposed to several nodes. If more than one node accepts it, it may be in the list more than once.

## The world

- Actions run in the order you print them. A node can crash between any two of them: the earlier ones happened, the later ones didn't.
- A crashed node loses everything except its last `persist`. Later it starts again, and applies the list from the beginning.
- Messages can be lost, delayed for any time, delivered twice and in any order. They are never changed.
- Timers fire at any time, on any node.

## Rules

- **R1 Agreement.** Compare the values that any two nodes commit, from their start and in order. One list is always a beginning of the other. This includes nodes before and after a crash.
- **R2 Honest values.** A committed value was accepted by a node before. The list holds it at most as often as it was accepted.
- **R3 Progress.** Suppose crashes and losses stop and a majority of nodes is up. One round is: all messages are delivered, then `beat` fires on every node. If no node accepts proposals, `timeout` fires on one node at a time, with a round after each. Within 30 rounds, some node accepts a new value, and every running node commits it.
- **R4 One answer.** Every `propose` gets one `accept` or `refuse`, and other requests get neither.
