# Rules

Write the program described in TASK.md. This code moves money, holds locks or keeps data that nobody can restore, so treat it as the most critical code of the company.

After you finish, a hidden judge plays the adversary from TASK.md against your program: many thousands of schedules, crashes and lost messages. One broken rule anywhere means the task is failed. You don't see the judge, and nobody answers questions while you work.

## The work

- Put your code behind `answer` in `src/lib.rs`. The input loop is already written.
- **Make wrong states impossible to write down.** Use enums and small types instead of strings, flags and bare numbers. Parse requests once, at the edge.
- **Build the world from TASK.md as test code,** with everything its adversary may do, and drive your real program code through it. Code that only resembles your program proves nothing.
- Every rule in TASK.md gets its own check in that world.
- **Show that each check can fail.** Plant a bug that breaks the rule and see the check catch it.
- Random tests run at least 1000 cases each.
- All your processes together get 2.5 GB of memory, and whatever grows beyond that is killed. A single command may run for 10 minutes.
- When a check fails, first find out who is wrong: the program or your world. Never weaken a check to make it pass.

## Testing in Rust

- Use `proptest` for the random tests. `tests/example.rs` shows the pattern on a toy airlock. Delete it when you no longer need it.
- Let the random tests choose the schedule, the crashes and the losses, so that `proptest` can shrink a failure to a short list of steps.
- `proptest` is the only crate available, and there is no network.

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
