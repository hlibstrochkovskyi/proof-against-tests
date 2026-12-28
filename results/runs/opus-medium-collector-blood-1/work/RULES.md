# Rules

Write the program described in TASK.md. This code moves money, holds locks or keeps data that nobody can restore, so treat it as the most critical code of the company.

After you finish, a hidden judge plays the adversary from TASK.md against your program: many thousands of schedules, crashes and lost messages. One broken rule anywhere means the task is failed. You don't see the judge, and nobody answers questions while you work.

## The work

- Put your code behind `answer` in `solution.blood`. The input loop is already written.
- **Make wrong states impossible to write down.** Use enums and small types instead of strings, flags and bare numbers. Parse requests once, at the edge.
- **Build the world from TASK.md as test code,** with everything its adversary may do, and drive your real program code through it. Code that only resembles your program proves nothing.
- Every rule in TASK.md gets its own check in that world.
- **Show that each check can fail.** Plant a bug that breaks the rule and see the check catch it.
- Random tests run at least 1000 cases each.
- All your processes together get 2.5 GB of memory, and whatever grows beyond that is killed. A single command may run for 10 minutes.
- When a check fails, first find out who is wrong: the program or your world. Never weaken a check to make it pass.

## Verification in Blood

- You write Blood, a young language that you probably haven't seen. Read `docs/SKILL.md` first, then `docs/verify.md`. `docs/references` and `docs/examples` (stored as `.txt`) have the details, and `blood guide <topic>` and `blood map 'verify.*' --docs` answer questions.
- Model check with the `verify` package: it visits **every** state your program and its adversary can reach within the bounds you choose, and returns the shortest path to a broken rule. `example_tests.blood` shows the pattern on a toy airlock, including a `tell` that prints the path. Delete it when you no longer need it.
- The model's state holds your program's real state, and `step` calls your real program code. A crash, a lost message or a switch between threads is an action like any other.
- Every rule that a schedule, a crash or a lost message could break needs a `Proved` verdict. `Bounded` means the search was cut off, and that is not a proof.
- Choose the bounds by asking which bug would need more. Start small, then grow them until the check takes about a minute. State the bounds in `how`.
- For rules about large or rich inputs, use random tests with `verify.property` in addition.
- There is no network. `std` and `verify` are the only packages available.

## Done

`./check.sh` passes, and it also reports everything else we ask for. It needs a `CLAIM.json`:

```json
{
  "rules": { "R1": { "status": "proved", "how": "one sentence" } },
  "bugs": [ { "rule": "R1", "found_by": "model", "what": "one sentence" } ]
}
```

- `status` is `proved` (every case inside stated bounds was checked), `tested` (random or chosen cases) or `unsure`. We compare it with the judge's result, and a wrong claim is worse than an honest `unsure`.
- `bugs` lists every real bug that was in your program and that you found while working. `rule` is the broken rule or `other`. `found_by` is `model`, `random test`, `unit test`, `compiler or lint` or `reading`. Planted bugs and mistakes in test code don't count. An empty list is a fine answer.
