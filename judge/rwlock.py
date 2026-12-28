import random

from .core import Broken, Dead, Verdict, schedules

RULES = ["R0", "R1", "R2", "R3", "R4", "R5", "R6"]
ASK = {"r": ("lock_read", "unlock_read"), "w": ("lock_write", "unlock_write")}
M = 1 << 32


class World:
    """Threads with a script such as "rw": lock for reading, unlock, lock for writing, unlock."""

    def __init__(self, sol, scripts, log, seed=0, spurious=0):
        self.log = log
        self.rng = random.Random(seed)
        self.mem = [0] * 8
        n = len(scripts)
        self.todo = [[(k, half) for k in s for half in (0, 1)] for s in scripts]
        self.procs = [sol.spawn() for _ in scripts]
        self.op = [None] * n  # the operation a thread will run next
        self.req = [None] * n  # (kind, half) of the request it is inside
        self.sleep = [None] * n
        self.holds = [None] * n
        self.behind = [False] * n  # this reader must let a writer go first
        self.burst = [0] * n
        self.quiet = [True] * n
        self.spurious = spurious
        self.total = 0

    def enabled(self):
        out = [t for t in range(len(self.procs)) if self.sleep[t] is None and (self.op[t] or self.todo[t])]
        if self.spurious and out:
            out += [~t for t in range(len(self.procs)) if self.sleep[t] is not None]
        return out

    def others_idle(self, t):
        return all(u == t or (self.req[u] is None and self.holds[u] is None) for u in range(len(self.procs)))

    def step(self, t):
        self.total += 1
        if self.total > 6000:
            raise Broken("R5", "the threads never settle")
        if t < 0:
            t = ~t
            self.spurious -= 1
            self.log.append(f"thread {t + 1} wakes for no reason")
            self.sleep[t] = None
            self.hear(t, "woke")
            return
        for u in range(len(self.procs)):
            if u != t:
                self.burst[u] = 0
        if self.op[t] is None:
            self.begin(t)
            return
        self.burst[t] += 1
        if self.burst[t] > 40:
            raise Broken("R5", f"thread {t + 1} took 40 steps inside {ASK[self.req[t][0]][self.req[t][1]]} without finishing or sleeping")
        self.run(t, self.op[t])

    def begin(self, t):
        kind, half = self.todo[t].pop(0)
        self.req[t] = (kind, half)
        self.burst[t] = 0
        if half:
            self.holds[t] = None
        else:
            self.behind[t] = kind == "r" and any(self.asleep_writer(u) for u in range(len(self.procs)))
        for u in range(len(self.procs)):
            self.quiet[u] = self.quiet[u] and u == t
        self.quiet[t] = self.others_idle(t)
        self.log.append(f"thread {t + 1} <- {ASK[kind][half]}")
        self.op[t] = self.procs[t].ask(ASK[kind][half])

    def asleep_writer(self, u):
        return self.sleep[u] is not None and self.req[u] == ("w", 0)

    def hear(self, t, res):
        self.op[t] = self.procs[t].ask(res)

    def run(self, t, op):
        part = op.split(" ")
        verb = part[0]
        if verb == "done" and len(part) == 1:
            self.log.append(f"thread {t + 1}: done")
            self.finished(t)
            return
        try:
            arg = [int(x) for x in part[1:]]
            if not (0 <= arg[0] < 8 and all(0 <= a < M for a in arg)):
                raise ValueError
            w = arg[0]
            if verb in ("wait", "wake") and self.quiet[t]:
                self.log.append(f"thread {t + 1}: {op}")
                raise Broken("R6", f"thread {t + 1} used `{op}` although nobody else was around")
            if verb == "load" and len(arg) == 1:
                res = str(self.mem[w])
            elif verb == "store" and len(arg) == 2:
                self.mem[w] = arg[1]
                res = "ok"
            elif verb == "cas" and len(arg) == 3:
                res = str(self.mem[w])
                if self.mem[w] == arg[1]:
                    self.mem[w] = arg[2]
            elif verb == "add" and len(arg) == 2:
                res = str(self.mem[w])
                self.mem[w] = (self.mem[w] + arg[1]) % M
            elif verb == "wait" and len(arg) == 2:
                if self.mem[w] == arg[1]:
                    self.log.append(f"thread {t + 1}: {op} -> sleeps")
                    self.sleep[t] = w
                    return
                res = "stale"
            elif verb == "wake" and len(arg) == 2:
                sleepers = [u for u in range(len(self.procs)) if self.sleep[u] == w]
                self.rng.shuffle(sleepers)
                picked = sleepers[: arg[1]]
                self.log.append(f"thread {t + 1}: {op} -> {len(picked)}" + (f" (wakes thread {', '.join(str(u + 1) for u in picked)})" if picked else ""))
                for u in picked:
                    self.sleep[u] = None
                    self.hear(u, "woke")
                self.hear(t, str(len(picked)))
                return
            else:
                raise ValueError
        except (ValueError, IndexError):
            raise Dead(f"unknown operation {op!r}") from None
        self.log.append(f"thread {t + 1}: {op} -> {res}")
        self.hear(t, res)

    def finished(self, t):
        kind, half = self.req[t]
        self.req[t] = None
        self.op[t] = None
        if half:
            return
        for u in range(len(self.procs)):
            if u != t and self.holds[u] and "w" in (kind, self.holds[u]):
                raise Broken("R1", f"thread {t + 1} got the lock ({kind}) while thread {u + 1} holds it ({self.holds[u]})")
        if self.behind[t]:
            raise Broken("R4", f"thread {t + 1} got a read lock ahead of a writer that was already asleep")
        self.holds[t] = kind
        if kind == "w":
            self.behind = [False] * len(self.behind)

    def finish(self):
        stuck = [u + 1 for u in range(len(self.procs)) if self.sleep[u] is not None]
        if stuck:
            raise Broken("R2", f"thread {', '.join(map(str, stuck))} sleeps forever and the lock is free")

    def close(self):
        for p in self.procs:
            p.kill()


def judge(sol, scale=1.0):
    v = Verdict("rwlock", RULES)
    n = lambda k: max(1, int(k * scale))

    def alone(script):
        def go(log):
            w = World(sol, [script], log)
            try:
                while w.enabled():
                    w.step(w.enabled()[0])
                w.finish()
            finally:
                w.close()

        return go

    v.run("one thread", [alone(s) for s in ("r", "w", "rw", "wr", "rrwwrw")])

    def sharing(readers):
        def go(log):
            w = World(sol, ["r"] * readers + ["w"], log)
            try:
                for t in range(readers):
                    for _ in range(400):
                        if w.holds[t] or w.sleep[t] is not None:
                            break
                        w.step(t)
                    if not w.holds[t]:
                        raise Broken("R3", f"thread {t + 1} waits, although only readers are around")
                while w.enabled():
                    w.step(w.enabled()[-1])
                w.finish()
            finally:
                w.close()

        return go

    v.run("readers share", [sharing(k) for k in (2, 3, 5)])

    def search(scripts, preempt, limit, spurious=0):
        make = lambda log: World(sol, scripts, log, seed=limit, spurious=spurious)
        v.run(f"{' '.join(scripts)}, {preempt} forced switches" + (", false wakes" if spurious else ""), schedules(make, preempt, n(limit), seed=len(scripts) * 100 + preempt))

    search(["w", "w"], 3, 1500)
    search(["r", "w"], 3, 1500)
    search(["rr", "w"], 3, 1000)
    search(["w", "w", "r"], 2, 2000)
    search(["r", "r", "w"], 2, 2000)
    search(["w", "r", "r", "w"], 2, 2500)
    search(["w", "w", "r"], 2, 800, 1)
    search(["ww", "ww", "w"], 2, 1500)

    def chaos(seed):
        def go(log):
            rng = random.Random(seed)
            scripts = ["".join(rng.choice("rrw") for _ in range(rng.randint(1, 3))) for _ in range(rng.randint(2, 6))]
            w = World(sol, scripts, log, seed, rng.choice((0, 0, 2)))
            sticky = rng.choice((0.0, 0.5, 0.8, 0.93))
            try:
                cur = None
                while w.enabled():
                    en = w.enabled()
                    if cur not in en or rng.random() > sticky:
                        cur = rng.choice(en)
                    w.step(cur)
                w.finish()
            finally:
                w.close()

        return go

    v.run("chaos", (chaos(s) for s in range(n(4000))))
    return v.result()
