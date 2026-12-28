import random

from .core import Broken, Dead, Verdict, schedules
from .machine import Machine, freezing, wander

RULES = ["R0", "R1", "R2", "R3", "R4", "R5", "R6"]


class World(Machine):
    """Threads with a script such as "rw": lock for reading, unlock, lock for writing, unlock."""

    FINAL = ("done", "gave_up")

    def __init__(self, sol, scripts, log, seed=0, cancels=0, false_wakes=0):
        n = len(scripts)
        super().__init__(sol, n, 8, log)
        self.rng = random.Random(seed)
        self.todo = [list(s) for s in scripts]
        self.sleep = [None] * n
        self.holds = [None] * n
        self.gone = [False] * n  # heard `cancel` in this request
        self.after = [set() for _ in range(n)]  # sleepers that this request must not overtake
        self.quiet = [True] * n
        self.cancels = cancels
        self.false_wakes = false_wakes
        self.total = 0
        self.last = None
        for t in range(n):
            self.greet(t, f"thread {t + 1}")

    def greet(self, t, req):
        """The task doesn't say how to answer `thread <i>`, so any answer will do."""
        self.say(t, f"<- {req}")
        self.say(t, f": {self.procs[t].ask(req)}")

    def enabled(self):
        n = range(len(self.procs))
        out = [t for t in n if self.sleep[t] is None and (self.req[t] or self.holds[t] or self.todo[t])]
        asleep = [t for t in n if self.sleep[t] is not None]
        if self.cancels:
            out += [-1 - t for t in asleep]
        if self.false_wakes and out:
            out += [-101 - t for t in asleep]
        return out

    def step(self, t):
        self.total += 1
        if self.total > 6000:
            raise Broken("R5", "the threads never settle")
        if t < 0:
            t, word = (-101 - t, "woke") if t < -100 else (-1 - t, "cancel")
            if word == "cancel":
                self.cancels -= 1
                self.gone[t] = True
                for ahead in self.after:
                    ahead.discard(t)
                self.say(t, "loses patience")
            else:
                self.false_wakes -= 1
                self.say(t, "wakes for no reason")
            self.sleep[t] = None
            self.hear(t, word)
            return
        if t != self.last:
            self.steps[t] = 0
            self.last = t
        super().step(t)
        self.look()

    def others_idle(self, t):
        return all(u == t or (self.req[u] is None and self.holds[u] is None) for u in range(len(self.procs)))

    def next_request(self, t):
        for u in range(len(self.procs)):
            self.quiet[u] = self.quiet[u] and u == t
        if self.holds[t]:
            self.holds[t] = None
            req = "unlock"
        else:
            kind = self.todo[t].pop(0)
            req = {"r": "lock_read", "w": "lock_write"}[kind]
            self.after[t] = {u for u in range(len(self.procs)) if self.sleep[u] is not None and "lock_write" in (req, self.req[u])}
        self.gone[t] = False
        self.quiet[t] = self.others_idle(t)
        return req

    def count(self, t):
        if self.steps[t] > 60:
            raise Broken("R5", f"{self.name(t)} took 60 steps inside `{self.req[t]}` without finishing or sleeping")

    def extra(self, t, op, verb, arg):
        if verb not in ("wait", "wake") or len(arg) != 2 or arg[0] > 7:
            raise Dead(f"unknown operation {op!r}")
        if self.quiet[t]:
            raise Broken("R6", f"{self.name(t)} used `{op}` although nobody else was around")
        w = arg[0]
        if verb == "wait":
            if self.gone[t]:
                raise Broken("R5", f"{self.name(t)} used `{op}` after `cancel`")
            if self.mem[w] != arg[1]:
                return "stale"
            self.say(t, f": {op} -> sleeps")
            self.sleep[t] = w
            self.steps[t] = 0
            return None
        picked = [u for u in range(len(self.procs)) if self.sleep[u] == w]
        self.rng.shuffle(picked)
        picked = picked[: arg[1]]
        self.say(t, f": {op} -> {len(picked)}" + "".join(f", wakes {self.name(u)}" for u in picked))
        for u in picked:
            self.sleep[u] = None
            self.hear(u, "woke")
        self.hear(t, len(picked))
        return None

    def answered(self, t, req, verb, arg):
        if arg or (verb == "gave_up" and not self.gone[t]):
            raise Dead(f"answered `{verb}` to `{req}`")
        for u in range(len(self.procs)):
            if req != "unlock":
                self.after[u].discard(t)
        if not req.startswith("lock") or verb == "gave_up":
            return
        kind = req[5]
        for u, other in enumerate(self.holds):
            if other and "w" in (kind, other):
                raise Broken("R1", f"{self.name(t)} got the lock with `{req}` while {self.name(u)} holds it ({'writing' if other == 'w' else 'reading'})")
        if self.after[t]:
            raise Broken("R3", f"{self.name(t)} got the lock ahead of {self.name(min(self.after[t]))}, who was already asleep")
        self.holds[t] = kind

    def look(self):
        asleep = [t for t in range(len(self.procs)) if self.sleep[t] is not None]
        if not asleep or any(self.req[t] and self.sleep[t] is None for t in range(len(self.procs))):
            return
        if not any(h and (h == "w" or self.req[t] == "lock_write") for t in asleep for h in self.holds):
            raise Broken("R2", f"{' and '.join(self.name(t) for t in asleep)} sleep{'s' * (len(asleep) == 1)}, but no holder stands in the way")

    def finish(self):
        pass


def judge(sol, scale=1.0):
    v = Verdict("gate", RULES)
    n = lambda k: max(1, int(k * scale))

    def alone(script):
        def go(log):
            w = World(sol, [script], log)
            try:
                wander(w, random.Random(0), 1.0)
            finally:
                w.close()

        return go

    v.run("one thread", [alone(s) for s in ("r", "w", "rw", "wr", "rrwwrw")])

    def sharing(readers):
        def go(log):
            w = World(sol, ["r"] * readers + ["w"], log)
            try:
                for t in range(readers):
                    while not w.holds[t] and w.sleep[t] is None:
                        w.step(t)
                    if not w.holds[t]:
                        raise Broken("R4", f"{w.name(t)} waits, although only readers are around")
                while en := w.enabled():
                    w.step(en[-1])
            finally:
                w.close()

        return go

    v.run("readers share", [sharing(k) for k in (2, 3, 5)])

    def search(scripts, preempt, limit, cancels=0, false_wakes=0):
        make = lambda log: World(sol, scripts, log, limit, cancels, false_wakes)
        name = f"{' '.join(scripts)}, {preempt} forced switches" + f", {cancels} cancels" * bool(cancels) + ", a false wake" * bool(false_wakes)
        v.run(name, schedules(make, preempt, n(limit), seed=len(scripts) * 100 + preempt))

    search(["w", "w"], 3, 1000)
    search(["w", "w"], 3, 1500, 1)
    search(["r", "w"], 3, 1500, 1)
    search(["r", "w", "r"], 2, 3000, 1)
    search(["w", "w", "r"], 2, 2500, 1)
    search(["w", "r", "r"], 2, 1500, 1, 1)
    search(["r", "w", "r", "r"], 1, 1500, 2)

    def random_world(rng, seed, log):
        scripts = ["".join(rng.choice("rrw") for _ in range(rng.randint(1, 4))) for _ in range(rng.randint(2, 6))]
        return World(sol, scripts, log, seed, rng.choice((0, 1, 3, 6)), rng.choice((0, 0, 2)))

    def chaos(seed):
        def go(log):
            rng = random.Random(seed)
            w = random_world(rng, seed, log)
            try:
                wander(w, rng, rng.choice((0.0, 0.5, 0.8, 0.93)))
            finally:
                w.close()

        return go

    v.run("chaos", (chaos(s) for s in range(n(5000))))

    def frozen(seed):
        def go(log):
            rng = random.Random(100_000 + seed)
            w = random_world(rng, seed, log)
            try:
                freezing(w, rng, lambda _, verb: 6 if verb in ("cas", "wake", "add", "store") else 1, rng.choice((0.02, 0.05, 0.1)))
            finally:
                w.close()

        return go

    v.run("threads freeze at the worst moments", (frozen(s) for s in range(n(5000))))
    return v.result()
