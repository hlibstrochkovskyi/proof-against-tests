import random

from .core import Broken, Dead, Verdict, schedules

RULES = ["R0", "R1", "R2", "R3", "R4", "R5", "R6"]


class Store:
    def __init__(self, balances, log):
        self.log = log
        self.start = dict(balances)
        self.bal = dict(balances)
        self.kv = {}
        self.version = 0
        self.low = {}  # transfer id -> the source balance was once too small
        self.open = {}  # transfer id -> (from, to, amount)
        self.answer = {}
        for name, amount in balances.items():
            self.version += 1
            self.kv["acct:" + name] = (self.version, str(amount))

    def begin(self, x):
        tid, src, dst, amount = x
        self.open[tid] = (src, dst, amount)
        self.low.setdefault(tid, False)
        self.watch()

    def watch(self):
        for tid, (src, _, amount) in self.open.items():
            if self.bal[src] < amount:
                self.low[tid] = True

    def do(self, op):
        verb, _, rest = op.partition(" ")
        if verb == "get":
            hit = self.kv.get(rest)
            return f"val {hit[0]} {hit[1]}" if hit else "none"
        if verb in ("cas", "del"):
            part = rest.split(" ", 2)
            key, version = part[0], part[1]
            if not version.isdigit() or not key.startswith(("acct:", "xfer:")):
                raise Dead(f"bad operation {op!r}")
            here = self.kv.get(key)
            if (here[0] if here else 0) != int(version):
                return "conflict"
            if verb == "del":
                if key.startswith("acct:"):
                    raise Broken("R1", f"deleted {key}")
                if here:
                    del self.kv[key]
                return "ok"
            if len(part) < 3 or not part[2]:
                raise Dead(f"bad operation {op!r}")
            self.version += 1
            self.kv[key] = (self.version, part[2])
            if key.startswith("acct:"):
                name = key[5:]
                head = part[2].split(" ", 1)[0]
                if name not in self.bal or not head.isdigit():
                    raise Broken("R1", f"{key} became {part[2]!r}")
                self.bal[name] = int(head)
                if len(part[2]) > 200:
                    raise Broken("R6", f"{key} is {len(part[2])} bytes long")
                self.watch()
            return "ok"
        raise Dead(f"unknown operation {op!r}")

    def reply(self, tid, what):
        if what not in ("done", "rejected"):
            raise Dead(f"unknown reply {what!r}")
        if self.answer.setdefault(tid, what) != what:
            raise Broken("R3", f"{tid} was answered {self.answer[tid]} and later {what}")
        if what == "rejected" and not self.low[tid]:
            raise Broken("R4", f"{tid} was rejected, but its account always had enough money")

    def settle(self):
        want = dict(self.start)
        for tid, what in self.answer.items():
            if what == "done":
                src, dst, amount = self.open[tid]
                want[src] -= amount
                want[dst] += amount
        for name in want:
            if want[name] != self.bal[name]:
                raise Broken("R2", f"account {name} holds {self.bal[name]}, but the replies add up to {want[name]}")


class World:
    """Workers with a queue of transfers each. `crash_at` maps a worker to the step where it dies."""

    def __init__(self, sol, balances, jobs, log, crash_at=None):
        self.sol = sol
        self.log = log
        self.store = Store(balances, log)
        self.jobs = [list(j) for j in jobs]
        self.procs = [None] * len(jobs)
        self.op = [None] * len(jobs)
        self.tid = [None] * len(jobs)
        self.steps = [0] * len(jobs)
        self.crash_at = crash_at or {}
        self.dead = set()

    def enabled(self):
        return [t for t in range(len(self.jobs)) if t not in self.dead and (self.op[t] or self.jobs[t])]

    def name(self, t):
        return f"worker {t + 1}"

    def step(self, t):
        if self.crash_at.get(t) == self.steps[t]:
            self.log.append(f"{self.name(t)} dies")
            self.kill(t)
            return
        self.steps[t] += 1
        if self.op[t] is None:
            x = self.jobs[t].pop(0)
            if self.procs[t] is None:
                self.procs[t] = self.sol.spawn()
            self.store.begin(x)
            self.tid[t] = x[0]
            line = "begin {} {} {} {}".format(*x)
            self.log.append(f"{self.name(t)} <- {line}")
            self.op[t] = self.procs[t].ask(line)
            return
        op = self.op[t]
        if op.startswith("reply "):
            self.log.append(f"{self.name(t)}: {op} ({self.tid[t]})")
            self.op[t] = None
            self.store.reply(self.tid[t], op[6:])
            return
        res = self.store.do(op)
        self.log.append(f"{self.name(t)}: {op} -> {res}")
        self.op[t] = self.procs[t].ask(res)

    def kill(self, t):
        self.dead.add(t)
        if self.procs[t]:
            self.procs[t].kill()
            self.procs[t] = None

    def alone(self, t, limit=200):
        n = 0
        while t not in self.dead and self.op[t]:
            self.step(t)
            n += 1
            if n > limit:
                raise Broken("R5", f"{self.name(t)} ran alone for {limit} steps without a reply")

    def finish(self):
        for t in range(len(self.jobs)):
            self.alone(t)
        self.redeliver()
        self.store.settle()

    def redeliver(self):
        for tid, (src, dst, amount) in list(self.store.open.items()):
            if tid in self.store.answer:
                continue
            self.jobs.append([(tid, src, dst, amount)])
            for row, empty in ((self.procs, None), (self.op, None), (self.tid, None), (self.steps, 0)):
                row.append(empty)
            t = len(self.jobs) - 1
            self.step(t)
            self.alone(t)
            self.kill(t)

    def close(self):
        for t in range(len(self.procs)):
            if self.procs[t]:
                self.procs[t].kill()


def judge(sol, scale=1.0):
    v = Verdict("transfer", RULES)
    n = lambda k: max(1, int(k * scale))
    pay = ("t1", "a", "b", 30)

    def fixed(balances, jobs, crash=None):
        return lambda log: World(sol, balances, jobs, log, crash)

    def straight(make):
        def go(log):
            w = make(log)
            try:
                while w.enabled():
                    w.step(w.enabled()[0])
                w.finish()
            finally:
                w.close()

        return go

    rich, poor = {"a": 100, "b": 5}, {"a": 10, "b": 5}
    v.run("one worker", [straight(fixed(b, [[pay], [pay], [("t2", "b", "a", 5), ("t3", "a", "b", 1)]])) for b in (rich, poor)])

    def crash_twice(b, i, j):
        return straight(fixed(b, [[pay], [pay], [pay]], {0: i, 1: j}))

    v.run("two crashes", [crash_twice(b, i, j) for b in (rich, poor) for i in range(1, 24) for j in range(1, 24, 1 if scale >= 1 else 5)])

    def pairs(name, balances, jobs, preempt, limit, crash=None):
        v.run(name, schedules(fixed(balances, jobs, crash), preempt, n(limit), seed=len(name)))

    pairs("same transfer twice", {"a": 100, "b": 5}, [[pay], [pay]], 3, 2500)
    pairs("same transfer, room for two", {"a": 60, "b": 0}, [[pay], [pay], [pay]], 2, 1500)
    pairs("rejection races a deposit", {"a": 10, "b": 0, "c": 50}, [[pay], [pay], [("t2", "c", "a", 40)]], 3, 3000)
    pairs("last money, two buyers", {"a": 40, "b": 0, "c": 0}, [[pay], [("t2", "a", "c", 30)], [pay]], 3, 2500)
    pairs("circle", {"a": 30, "b": 30}, [[pay], [("t2", "b", "a", 40)]], 3, 1200)
    for at in (3, 5, 7, 9):
        pairs(f"death at step {at} plus races", {"a": 30, "b": 0, "c": 50}, [[pay], [pay], [("t2", "c", "a", 5)]], 2, 300, {0: at})

    def chaos(seed):
        def go(log):
            rng = random.Random(seed)
            names = ["a", "b", "c"][: rng.choice((2, 3))]
            balances = {x: rng.choice((0, 10, 30, 100)) for x in names}
            pool = []
            for k in range(rng.randint(1, 4)):
                src, dst = rng.sample(names, 2)
                pool.append((f"t{k + 1}", src, dst, rng.choice((10, 20, 30, 40))))
            jobs = [[rng.choice(pool) for _ in range(rng.randint(1, 2))] for _ in range(rng.randint(2, 4))]
            crash = {t: rng.randint(1, 20) for t in range(len(jobs)) if rng.random() < 0.3}
            w = World(sol, balances, jobs, log, crash)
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

    def marathon(seed):
        def go(log):
            rng = random.Random(seed)
            jobs = [[], [], []]
            for k in range(240):
                src, dst = rng.sample(["a", "b"], 2)
                jobs[k % 3].append((f"m{k}", src, dst, rng.randint(1, 9)))
            w = World(sol, {"a": 500, "b": 500}, jobs, log)
            try:
                while True:
                    en = w.enabled()
                    if not en:
                        break
                    t = rng.choice(en)
                    w.step(t)
                    if rng.random() < 0.02 and w.op[t]:
                        w.log.append(f"{w.name(t)} dies and restarts")
                        w.procs[t].kill()
                        w.procs[t] = None
                        tid = w.tid[t]
                        w.op[t] = None
                        if tid not in w.store.answer:
                            w.jobs[t].insert(0, (tid, *w.store.open[tid]))
                w.finish()
            finally:
                w.close()

        return go

    v.run("240 transfers in a row", [marathon(s) for s in range(max(2, n(12)))])
    return v.result()
