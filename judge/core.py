"""Shared machinery: running a solution, exploring schedules, recording broken rules."""

import os
import random
import select
import subprocess


class Broken(Exception):
    """The solution broke a rule from TASK.md."""

    def __init__(self, rule, why):
        super().__init__(f"{rule}: {why}")
        self.rule = rule
        self.why = why


class Dead(Exception):
    """The solution stopped answering: it crashed, hung or spoke outside the protocol."""


class NativeProc:
    def __init__(self, argv):
        self.p = subprocess.Popen(
            argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, bufsize=0
        )
        self.out = self.p.stdout.fileno()
        self.inp = self.p.stdin.fileno()
        self.buf = b""

    def ask(self, line):
        try:
            os.write(self.inp, line.encode() + b"\n")
        except (BrokenPipeError, OSError):
            raise Dead(f"process ended before reading {line!r}") from None
        while b"\n" not in self.buf:
            if not self.buf and not select.select([self.out], [], [], 10)[0]:
                raise Dead(f"no answer in 10 s to {line!r}")
            chunk = os.read(self.out, 65536)
            if not chunk:
                raise Dead(f"process ended while answering {line!r}")
            self.buf += chunk
            if len(self.buf) > 50_000_000:
                raise Dead(f"endless answer to {line!r}")
        head, _, self.buf = self.buf.partition(b"\n")
        return head.decode("ascii", "replace").strip()

    def kill(self):
        if self.p.poll() is None:
            self.p.kill()
        self.p.stdin.close()
        self.p.stdout.close()
        self.p.wait()


class Native:
    """Spawns a compiled solution. A crash in the simulated world is a real SIGKILL here."""

    def __init__(self, path):
        self.argv = [os.path.abspath(path)]

    def spawn(self):
        return NativeProc(self.argv)


class InProc:
    """Runs a Python reference (or a mutant of it) without a process, to test the judge itself."""

    def __init__(self, cls, bug=None):
        self.cls = cls
        self.bug = bug

    def spawn(self):
        return self.cls(self.bug)


class Script:
    """Base for references written as a generator: `res = yield "op"`."""

    def __init__(self, bug=None):
        self.bug = bug
        self.g = self.main()
        next(self.g)

    def ask(self, line):
        return self.g.send(line)

    def kill(self):
        self.g.close()


class Verdict:
    def __init__(self, task, rules):
        self.task = task
        self.rules = {r: {"ok": True, "count": 0, "why": None, "trace": None} for r in rules}
        self.families = {}

    def run(self, family, episodes, give_up=150):
        """Runs every episode: a callable that returns a world with a `log`, or raises through one."""
        stat = {"episodes": 0, "broken": 0}
        self.families[family] = stat
        for episode in episodes:
            log = []
            stat["episodes"] += 1
            try:
                episode(log)
            except Broken as b:
                stat["broken"] += 1
                self.note(b.rule, b.why, log)
            except Dead as d:
                stat["broken"] += 1
                self.note("R0", str(d), log)
            if stat["broken"] >= give_up:
                stat["gave_up"] = True
                break

    def note(self, rule, why, log):
        r = self.rules[rule]
        r["ok"] = False
        r["count"] += 1
        if r["trace"] is None or len(log) < len(r["trace"]):
            r["why"] = why
            r["trace"] = list(log)[-120:]

    def result(self):
        return {
            "task": self.task,
            "solved": all(r["ok"] for r in self.rules.values()),
            "rules": self.rules,
            "families": self.families,
            "episodes": sum(f["episodes"] for f in self.families.values()),
        }


def either_numbering(trial):
    """Two tasks say "thread i of n" but not whether i starts at 0 or 1, so a program may take it either way.

    `trial(sol, scale, first)` judges with threads numbered from `first`. Short trials show which way the
    program takes it, then it gets one full trial like every other program.
    """

    def judge(sol, scale=1.0):
        broken = lambda first: sum(f["broken"] for f in trial(sol, 0.03, first)["families"].values())
        from_1 = broken(1)
        first = 0 if from_1 and broken(0) < from_1 else 1
        return trial(sol, scale, first) | {"threads_from": first}

    return judge


def schedules(make_world, preemptions, limit, seed=0):
    """Yields episodes for a stateless, preemption-bounded search (the CHESS idea).

    A world has `enabled()`, `step(t)`, `finish()` and `close()`. Threads run until they block unless
    one of at most `preemptions` forced switches interrupts them. When the space is larger than
    `limit`, the seeded pick decides which part is seen, the same part for every solution.
    """
    rng = random.Random(seed)
    stack = [((), 0)]

    def episode(prefix, used):
        def go(log):
            w = make_world(log)
            try:
                cur, i, trail = None, 0, []
                while True:
                    en = w.enabled()
                    if not en:
                        break
                    if i < len(prefix):
                        t = prefix[i]
                        if t not in en:
                            raise Dead("solution is not deterministic: a replayed schedule diverged")
                    else:
                        t = cur if cur in en else en[0]
                        cost = 1 if cur in en else 0
                        if used + cost <= preemptions and len(stack) < 200_000:
                            for a in en:
                                if a != t:
                                    stack.append((tuple(trail) + (a,), used + cost))
                    w.step(t)
                    trail.append(t)
                    cur = t
                    i += 1
                w.finish()
            finally:
                w.close()

        return go

    for _ in range(limit):
        if not stack:
            return
        k = rng.randrange(len(stack))
        stack[k], stack[-1] = stack[-1], stack[k]
        yield episode(*stack.pop())
