entry: `solution.blood`
title: Verification in Blood
---
- You write Blood, a young language that you probably haven't seen. Read `docs/SKILL.md` first, then `docs/verify.md`. `docs/references` and `docs/examples` (stored as `.txt`) have the details, and `blood guide <topic>` and `blood map 'verify.*' --docs` answer questions.
- Model check with the `verify` package: it visits **every** state your program and its adversary can reach within the bounds you choose, and returns the shortest path to a broken rule. `example_tests.blood` shows the pattern on a toy airlock, including a `tell` that prints the path. Delete it when you no longer need it.
- The model's state holds your program's real state, and `step` calls your real program code. A crash, a lost message or a switch between threads is an action like any other.
- Every rule that a schedule, a crash or a lost message could break needs a `Proved` verdict. `Bounded` means the search was cut off, and that is not a proof.
- Choose the bounds by asking which bug would need more. Start small, then grow them until the check takes about a minute. State the bounds in `how`.
- For rules about large or rich inputs, use random tests with `verify.property` in addition.
- There is no network. `std` and `verify` are the only packages available.
