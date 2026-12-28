import random

from .core import Broken, Dead, Verdict, either_numbering
from .machine import Machine, freezing, ranked, wander

RULES = ["R0", "R1", "R2", "R3", "R4", "R5"]


def explains(ops):
    """Is there an order of the requests that a first-in, first-out queue would answer like this?"""
    before = [sum(1 << j for j, b in enumerate(ops) if b["to"] < a["from"]) for a in ops]
    dead, full = set(), (1 << len(ops)) - 1

    def go(done, items):
        if done == full:
            return True
        if (done, items) in dead:
            return False
        for i, a in enumerate(ops):
            if done >> i & 1 or before[i] & ~done:
                continue
            if a["put"]:
                rest = (*items, a["put"])
            elif a["got"] == (items[0] if items else 0):
                rest = items[1:]
            else:
                continue
            if go(done | 1 << i, rest):
                return True
        dead.add((done, items))
        return False

    return go(0, ())


class World(Machine):
    FINAL = ("done", "ready")

    def __init__(self, sol, scripts, log, seed=0, losses=(), first=1):
        n = len(scripts)
        self.first = first
        super().__init__(sol, n, 1024, log)
        self.rng = random.Random(seed)
        self.todo = [list(s) for s in scripts]
        self.losses = sorted(losses)
        self.past = {}  # every value a word got since it was last safe
        self.up = [False] * n
        self.now = 0
        self.progress = 0  # when a request was last answered
        self.ops = []
        self.open = [None] * n  # the unfinished put or take
        self.count_ok = [0] * n
        self.last = [0] * n
        self.failed = 0
        self.given = [0] * n  # requests a thread got in its whole life, which the task limits to 40
        self.saves = [0] * n
        self.running = None

    def name(self, t):
        return f"thread {t + self.first}"

    def enabled(self):
        return [t for t in range(len(self.procs)) if self.req[t] or self.todo[t] or not self.up[t]]

    def step(self, t):
        self.now += 1
        if self.losses and self.now >= self.losses[0]:
            self.losses.pop(0)
            self.power_loss()
            return
        if self.now - self.progress > 3000 * len(self.procs):
            raise Broken("R4", "the threads keep running, but none of them finishes a request")
        if t != self.running:
            self.running = t
            self.steps[t] = 0
            self.saves[t] = 0
        super().step(t)

    def power_loss(self):
        self.failed += 1
        self.progress = self.now
        mood = self.rng.choice((None, None, 0, -1))
        kept = []
        for w, values in self.past.items():
            v = self.rng.choice(values) if mood is None else values[mood]
            if v != self.mem[w]:
                kept.append(f"word {w} falls back to {v}")
            self.mem[w] = v
        self.past = {}
        self.log.append("the power fails" + "".join(f", {k}" for k in kept))
        for t, p in enumerate(self.procs):
            p.kill()
            self.procs[t] = self.sol.spawn()
            self.req[t] = self.op[t] = None
            self.up[t] = False
        self.running = None

    def next_request(self, t):
        self.saves[t] = 0
        if not self.up[t]:
            return f"start {t + self.first} {len(self.procs)}"
        req = self.todo[t].pop(0)
        self.given[t] += 1
        assert self.given[t] <= 40, "the judge must keep its own promise"
        self.open[t] = {"put": int(req[4:]) if req != "take" else 0, "got": 0, "from": self.now, "to": None}
        return req

    def count(self, t):
        if self.steps[t] > 3000:
            raise Broken("R4", f"{self.name(t)} took more than 3000 steps for `{self.req[t]}`, although nobody else moved")

    def memory(self, op, verb, arg):
        before = self.mem[arg[0]] if arg and arg[0] < len(self.mem) else None
        res = super().memory(op, verb, arg)
        if res is not None and self.mem[arg[0]] != before:
            self.past.setdefault(arg[0], [before]).append(self.mem[arg[0]])
        return res

    def extra(self, t, op, verb, arg):
        if verb != "save" or len(arg) != 1 or arg[0] >= len(self.mem):
            raise Dead(f"unknown operation {op!r}")
        self.past.pop(arg[0], None)
        self.saves[t] += 1
        if self.saves[t] > 10 and self.up[t]:
            raise Broken("R5", f"{self.name(t)} saved more than 10 times during `{self.req[t]}`, although nobody else moved")
        return "ok"

    def answered(self, t, req, verb, arg):
        self.progress = self.now
        now = self.open[t]
        if req.startswith("start"):
            if verb != "ready" or len(arg) != 2:
                raise Dead(f"wrong answer to `{req}`")
            k, r = arg
            self.up[t] = True
            if k < self.count_ok[t]:
                raise Broken("R2", f"{self.name(t)} got {self.count_ok[t]} answers, but after the power loss only {k} requests have taken effect")
            if k > self.count_ok[t] + bool(now):
                raise Broken("R3", f"{self.name(t)} says {k} requests have taken effect, but it had only {self.count_ok[t] + bool(now)}")
            if k == self.count_ok[t]:
                self.open[t] = None
                if r != self.last[t]:
                    raise Broken("R3", f"{self.name(t)} says its last request returned {r}, but it returned {self.last[t]}")
                return
            if now["put"] and r:
                raise Broken("R3", f"{self.name(t)} says a `put` returned {r}")
            self.close_op(t, r)
            return
        if verb != "done" or len(arg) != (req == "take"):
            raise Dead(f"wrong answer to `{req}`")
        self.close_op(t, arg[0] if arg else 0)

    def close_op(self, t, got):
        op, self.open[t] = self.open[t], None
        op["got"], op["to"] = got, self.now
        self.ops.append(op)
        self.count_ok[t] += 1
        self.last[t] = got

    def finish(self):
        """Empties the queue, then looks for an order that explains everything."""
        for _ in range(len(self.ops) + 1):
            t = next(t for t, given in enumerate(self.given) if given < 40)
            self.todo[t].append("take")
            while self.todo[t] or self.req[t]:
                self.step(t)
            if not self.last[t]:
                break
        if not explains(self.ops):
            told = ", ".join(f"put {o['put']}" if o["put"] else f"take = {o['got']}" for o in self.ops)
            raise Broken("R2" if self.failed else "R1", f"no order of a queue explains these answers: {told}")


@either_numbering
def judge(sol, scale, first):
    v = Verdict("pqueue", RULES)
    n = lambda k: max(1, int(k * scale))

    def scripts(rng, threads, most):
        value = iter(range(rng.choice((1, 999_900)), 10**7))
        return [[f"put {next(value)}" if rng.random() < 0.55 else "take" for _ in range(rng.randint(1, most))] for _ in range(threads)]

    def play(seed, threads, most, losses, how):
        def go(log):
            rng = random.Random(seed)
            w = World(sol, scripts(rng, threads, most), log, seed, losses(rng), first)
            try:
                how(w, rng)
            finally:
                w.close()

        return go

    calm = lambda w, rng: wander(w, rng, 1.0)
    never = lambda rng: ()
    v.run("one thread", (play(s, 1, 8, never, calm) for s in range(n(100))))

    def long(log):
        w = World(sol, [["put 1000000", "take"] * 10 + ["put 7"] * 5 for _ in range(4)], log, first=first)
        try:
            wander(w, random.Random(1), 0.5)
        finally:
            w.close()

    v.run("many requests", [long])

    def every(seed):
        """The same schedule again and again, and the power fails one step later each time."""
        for at in range(1, 90):
            yield play(seed, 1 + seed % 3, 2, lambda rng, at=at: (at,), lambda w, rng: wander(w, rng, rng.choice((0.3, 0.7, 0.9))))

    v.run("power loss at every step", (e for s in range(n(60)) for e in every(s)))

    def some(rng):
        return [rng.randrange(1, 160) for _ in range(rng.choice((0, 1, 1, 2, 3)))]

    crowd = lambda seed: random.Random(-1 - seed).choice((2, 2, 3, 3, 4))
    hot = lambda _, verb: 6 if verb in ("cas", "store", "save") else 1
    v.run("chaos", (play(10_000 + s, crowd(s), 4, some, lambda w, rng: wander(w, rng, rng.choice((0.0, 0.5, 0.8, 0.95)))) for s in range(n(6000))))
    v.run("few switches at the worst moments", (play(30_000 + s, crowd(s), 3, some, lambda w, rng: ranked(w, rng, len(w.procs), rng.randint(1, 5), 120)) for s in range(n(3000))))
    v.run("threads freeze at the worst moments", (play(50_000 + s, crowd(s), 3, some, lambda w, rng: freezing(w, rng, hot, rng.choice((0.03, 0.08)), (5, 20, 60))) for s in range(n(6000))))

    def behind(seed):
        """One thread stops somewhere in its request, and the others leave it far behind. Then it runs alone."""

        def go(log):
            rng = random.Random(70_000 + seed)
            n = rng.choice((2, 3, 4))
            late = rng.randrange(n)
            value = iter(range(1, 1000))
            some = lambda k: [f"put {next(value)}" if rng.random() < 0.6 else "take" for _ in range(k)]
            w = World(sol, [some(1 if t == late else rng.randint(4, 16 // (n - 1))) for t in range(n)], log, seed, first=first)
            try:
                for _ in range(rng.randint(1, 14)):
                    if late in w.enabled():
                        w.step(late)
                others = lambda: [t for t in w.enabled() if t != late]
                cur = None
                while en := others():
                    if cur not in en or rng.random() < 0.05:
                        cur = rng.choice(en)
                    w.step(cur)
                while late in w.enabled():
                    w.step(late)
                w.finish()
            finally:
                w.close()

        return go

    v.run("one thread is left far behind", (behind(s) for s in range(n(600))))
    return v.result()
