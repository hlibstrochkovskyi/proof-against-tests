entry: `src/lib.rs`
title: Testing in Rust
---
- Use `proptest` for the random tests. `tests/example.rs` shows the pattern on a toy airlock. Delete it when you no longer need it.
- Let the random tests choose the schedule, the crashes and the losses, so that `proptest` can shrink a failure to a short list of steps.
- `proptest` is the only crate available, and there is no network.
