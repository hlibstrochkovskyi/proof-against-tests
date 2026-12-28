entry: `src/lib.rs`
title: Verification in Rust
---
- Model check with `stateright`: it visits **every** state your program and its adversary can reach within the bounds you choose, and returns the shortest path to a broken rule. `tests/example.rs` shows the pattern on a toy airlock. Delete it when you no longer need it.
- The model's state holds your program's real state, and `next_state` calls your real program code. A crash, a lost message or a switch between threads is an action like any other.
- Every rule that a schedule, a crash or a lost message could break needs a finished check. If the search was cut off before it had seen every state, that is not a proof.
- Choose the bounds by asking which bug would need more. Start small, then grow them until the check takes about a minute. State the bounds in `how`.
- For rules about large or rich inputs, use random tests with `proptest` in addition.
- `proptest` and `stateright` are the only crates available, and there is no network.
