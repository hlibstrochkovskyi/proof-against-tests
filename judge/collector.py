import random

from .core import Broken, Dead, Verdict, either_numbering
from .machine import Machine, freezing, ranked, wander

RULES = ["R0", "R1", "R2", "R3", "R4", "R5"]


class World(Machine):
    """Threads 0 to apps-1 are apps, the last one is the collector."""

    FINAL = ("done",)

    def __init__(self, sol, apps, objects, plans, log, busy=False, first=1):
        super().__init__(sol, apps + 1, 128, log)
        self.first = first
        self.apps = apps
        self.boss = apps
        self.objects = objects
        self.collects = 2  # how many are still to come once the apps have finished
        self.busy = busy
        self.field = {o: [0, 0] for o in range(1, objects + 1)}
        self.free = list(range(objects, 1, -1))
        self.born = dict.fromkeys(self.field, 0)  # how often an object was freed
        self.holds = [set() for _ in range(apps)]
        self.seen = [{} for _ in range(apps + 1)]  # objects an unfinished request knows, with `born`
        self.values = [set() for _ in range(apps)]  # what the field of an unfinished read has held
        self.wrote = [0] * apps
        self.waste = []  # garbage at the start of the last two collections
        self.credit = [0] * apps
        self.planned = [False] * apps  # is the current request part of the plan?
        self.waits = False
        self.alone = 0
        self.plan = [p(self, t) for t, p in enumerate(plans)]
        self.ready = [next(p, None) for p in self.plan]
        for t in range(apps):
            self.greet(t, f"app {t + first} {apps} {objects}")
        self.greet(self.boss, f"collector {apps} {objects}")

    def name(self, t):
        return "collector" if t == self.boss else f"app {t + self.first}"

    def enabled(self):
        out = [t for t in range(self.apps) if self.req[t] or self.ready[t] or self.credit[t]]
        if (self.req[self.boss] or self.collects or self.working()) and not (self.waits and out):
            out.append(self.boss)
        return out

    def working(self):
        return any(self.ready[t] or (self.req[t] and self.planned[t]) for t in range(self.apps))

    def live(self, *more):
        """Everything reachable from what the apps hold, and from `more`."""
        out = {1, *more}.union(*self.holds)
        todo = list(out)
        while todo:
            for v in self.field[todo.pop()]:
                if v and v not in out:
                    out.add(v)
                    todo.append(v)
        return out

    def garbage(self):
        kept = self.live(*(o for s in self.seen[: self.apps] for o in s))
        return {(o, self.born[o]) for o in self.field if o not in self.free and o not in kept}

    def next_request(self, t):
        self.waits = False
        if t == self.boss:
            if not self.working():
                self.collects -= 1
            self.waste.append(self.garbage())
            return "collect"
        if not self.ready[t]:
            self.credit[t] = 0
            self.planned[t] = False
            return "rest"
        req, self.ready[t] = self.ready[t], None
        self.planned[t] = True
        verb, *arg = req.split(" ")
        if verb == "drop":  # the unfinished request still knows the object, so it's not garbage yet
            self.holds[t].discard(int(arg[0]))
            self.know(t, int(arg[0]))
        if verb == "read":
            self.values[t] = {self.field[int(arg[0])][int(arg[1])]}
        self.wrote[t] = 0
        return req

    def count(self, t):
        if t != self.boss:
            self.waits = False
            if self.steps[t] > 40:
                raise Broken("R4", f"{self.name(t)} took more than 40 steps for `{self.req[t]}`")
            return
        self.alone += 1
        if self.alone > 1500:
            raise Broken("R5", "the collector took more than 1500 steps without a pause")
        if self.steps[t] > (4000 if self.busy else 20_000):
            raise Broken("R5", f"`collect` still isn't finished after {self.steps[t] - 1} steps")

    def set(self, t, o, f, v):
        self.field[o][f] = v
        for u in range(self.apps):
            if self.req[u] == f"read {o} {f}":
                self.values[u].add(v)
        self.wrote[t] += 1
        if self.req[t] != f"write {o} {f} {v}" or self.wrote[t] > 1:
            raise Broken("R3", f"{self.name(t)} changed field {f} of object {o} to {v} during `{self.req[t]}`")

    def extra(self, t, op, verb, arg):
        size = {"get": 2, "put": 3, "swap": 4, "take": 0, "free": 1, "pause": 0}.get(verb)
        on_heap = verb in ("get", "put", "swap", "free")
        if size != len(arg) or (on_heap and arg[0] not in self.field) or (on_heap and size > 1 and arg[1] > 1):
            raise Dead(f"unknown operation {op!r}")
        if verb == "get":
            v = self.field[arg[0]][arg[1]]
            self.know(t, v)
            return v
        if verb == "put" and t != self.boss:
            self.set(t, *arg)
            return "ok"
        if verb == "swap" and t != self.boss:
            o, f, old, new = arg
            v = self.field[o][f]
            self.know(t, v)
            if v == old:
                self.set(t, o, f, new)
            return v
        if verb == "take" and self.req[t] == "new":
            o = self.free.pop()
            self.know(t, o)
            return o
        if verb == "free" and t == self.boss:
            o = arg[0]
            self.log.append(f"collector : free {o}")
            if o in self.free:
                raise Broken("R1", f"object {o} was freed twice")
            if o in self.live():
                who = [self.name(u) for u in range(self.apps) if o in self.holds[u]]
                raise Broken("R1", f"object {o} was freed while {f'{who[0]} holds it' if who else 'a live object points to it'}")
            self.field[o] = [0, 0]
            self.free.append(o)
            self.born[o] += 1
            return "ok"
        if verb == "pause" and t == self.boss:
            self.waits = True
            self.alone = 0
            if not any(self.credit):
                self.credit = [1] * self.apps
            return "ok"
        raise Dead(f"operation {op!r} is not allowed during `{self.req[t]}`")

    def know(self, t, o):
        if o:
            self.seen[t][o] = self.born[o]

    def answered(self, t, req, _, arg):
        verb = req.split(" ")[0]
        if len(arg) != (verb in ("read", "new")):
            raise Dead(f"wrong answer to `{req}`")
        seen, self.seen[t] = self.seen[t], {}
        if t == self.boss:
            self.alone = 0
            self.waits = True
            if verb == "collect" and len(self.waste) > 1:
                old = self.waste[-2] & {(o, self.born[o]) for o in self.field if o not in self.free}
                if old:
                    raise Broken("R2", f"object {min(old)[0]} was garbage before the last two collections and still isn't free")
            return
        res = arg[0] if arg else None
        if verb == "write" and self.wrote[t] != 1:
            raise Broken("R3", f"{self.name(t)} finished `{req}` without writing")
        if verb == "read" and res not in self.values[t]:
            raise Broken("R3", f"`{req}` answered {res}, but the field never held that during the request")
        if verb == "new" and res not in seen:
            raise Dead(f"`new` answered {res}, which it didn't take")
        if res:
            if res in self.free or seen.get(res, self.born[res]) != self.born[res]:
                raise Broken("R1", f"{self.name(t)} got object {res} from `{req}`, but the collector freed it meanwhile")
            if res > 1:
                self.holds[t].add(res)
                assert len(self.holds[t]) < 6, "with object 1, an app never holds more than 6"
        if self.planned[t]:
            try:
                self.ready[t] = self.plan[t].send(res)
            except StopIteration:
                self.ready[t] = None

    def finish(self):
        pass


def app(seed, moves, crowd=0.0):
    """An app that builds, moves and forgets objects. With chance `crowd` it works on the field that all apps fight for."""

    def plan(w, t):
        rng = random.Random(seed)
        room = lambda k: len(w.holds[t]) + k <= 5
        kinds = ("push", "push", "push", "pop", "pop", "hide", "hide", "read", "link", "cut", "drop", "drop")
        done = 0
        while moves is None or done < moves:
            done += 1
            mine = [1, *sorted(w.holds[t])]
            o, f = (1, 0) if rng.random() < crowd else (rng.choice(mine), rng.randrange(2))
            kind = rng.choice(kinds)
            if kind == "push" and len(w.free) > w.apps and room(2):
                x = yield "new"
                y = yield f"read {o} {f}"
                if y and rng.random() < 0.8:
                    yield f"write {x} {rng.randrange(2)} {y}"
                yield f"write {o} {f} {x}"
                for each in {x, y} - {0, 1}:
                    if rng.random() < 0.8:
                        yield f"drop {each}"
            elif kind in ("pop", "hide") and room(2):
                x = yield f"read {o} {f}"
                if not x:
                    continue
                y = 0
                if kind == "pop":
                    y = yield f"read {x} {rng.randrange(2)}"
                yield f"write {o} {f} {y}"
                if rng.random() < 0.5:
                    yield f"write {rng.choice(mine)} {rng.randrange(2)} {x}"
                for each in {x, y} - {0, 1}:
                    if rng.random() < 0.5:
                        yield f"drop {each}"
            elif kind == "read" and room(1):
                yield f"read {o} {f}"
            elif kind == "link":
                yield f"write {o} {f} {rng.choice(mine)}"
            elif kind == "cut":
                yield f"write {o} {f} 0"
            elif kind == "drop" and len(mine) > 1:
                yield f"drop {rng.choice(mine[1:])}"
        if rng.random() < 0.6:
            for f in (0, 1):
                yield f"write 1 {f} 0"
            for o in sorted(w.holds[t]):
                yield f"drop {o}"

    return plan


def duel(seed, moves):
    """An app that only works on field 0 of object 1, where another app does the same."""

    def plan(w, t):
        rng = random.Random(seed)
        for _ in range(moves):
            kind = rng.choice(("give", "give", "look", "look", "cut", "back"))
            if kind == "give" and len(w.free) > w.apps and len(w.holds[t]) < 4:
                x = yield "new"
                yield f"write 1 0 {x}"
                if rng.random() < 0.9:
                    yield f"drop {x}"
            elif kind == "look" and len(w.holds[t]) < 4:
                x = yield "read 1 0"
                if x > 1 and rng.random() < 0.4:
                    yield f"drop {x}"
            elif kind == "cut":
                yield "write 1 0 0"
            elif kind == "back" and w.holds[t]:
                x = rng.choice(sorted(w.holds[t]))
                yield f"write 1 0 {x}"
                if rng.random() < 0.7:
                    yield f"drop {x}"
            if rng.random() < 0.5:
                yield "rest"

    return plan


def walker(seed, moves):
    """An app that keeps a chain of objects, and cuts pieces out of it while it holds nothing else."""

    def plan(w, t):
        rng = random.Random(seed)
        for _ in range(moves):
            if len(w.free) > w.apps and rng.random() < 0.5:
                x = yield "new"
                y = yield "read 1 0"
                yield f"write {x} 0 {y}"
                yield f"write 1 0 {x}"
            else:
                a, b = 1, (yield "read 1 0")
                while b > 1 and rng.random() < 0.6:
                    a, b = b, (yield f"read {b} 0")
                if b > 1:
                    yield f"write {a} 0 {rng.choice((0, (yield f'read {b} 0')))}"
                    for o in sorted(w.holds[t] - {b}):
                        yield f"drop {o}"
                    for _ in range(rng.choice((0, 15))):
                        yield "rest"
            for o in sorted(w.holds[t]):
                yield f"drop {o}"
        yield "write 1 0 0"

    return plan


@either_numbering
def judge(sol, scale, first):
    v = Verdict("collector", RULES)
    n = lambda k: max(1, int(k * scale))

    def warm(w, rng, steps):
        """Lets the apps build something before the collector starts."""
        for _ in range(steps):
            if en := [t for t in w.enabled() if t != w.boss]:
                w.step(rng.choice(en))

    def random_world(rng, seed, log):
        apps = rng.choice((1, 2, 2, 3, 3, 4))
        crowd = rng.choice((0.0, 0.5, 0.9, 0.9))
        plans = [app(seed * 10 + t, rng.randint(3, 12), crowd) for t in range(apps)]
        return World(sol, apps, max(apps + 3, rng.choice((4, 5, 5, 6, 8, 10))), plans, log, first=first)

    def alone(seed):
        def go(log):
            w = World(sol, 1, 8, [app(seed, 12)], log, first=first)
            try:
                wander(w, random.Random(seed), 1.0)
            finally:
                w.close()

        return go

    v.run("one app, then the collector", (alone(s) for s in range(n(200))))

    def ranks(seed):
        def go(log):
            rng = random.Random(100_000 + seed)
            w = random_world(rng, seed, log)
            try:
                warm(w, rng, rng.choice((0, 30, 80)))
                ranked(w, rng, w.apps + 1, rng.randint(1, 6), rng.choice((80, 200, 500)))
            finally:
                w.close()

        return go

    v.run("few switches at the worst moments", (ranks(s) for s in range(n(2500))))

    def fight(seed):
        """Two apps fight for one field, and freeze between reading and writing it."""

        def go(log):
            rng = random.Random(400_000 + seed)
            w = World(sol, 2, 4, [duel(900_000 + seed * 10 + t, rng.randint(5, 10)) for t in range(2)], log, first=first)
            try:
                freezing(w, rng, lambda t, verb: t < 2 and verb in ("get", "swap"), 0.6, (40, 80), 0.3)
            finally:
                w.close()

        return go

    v.run("fights for one field", (fight(s) for s in range(n(8000))))

    def chain(seed):
        """The heap is a chain, and the collector freezes while it walks along or frees."""

        def go(log):
            rng = random.Random(600_000 + seed)
            apps = rng.choice((1, 1, 2))
            w = World(sol, apps, apps + 5, [walker(700_000 + seed * 10 + t, rng.randint(5, 12)) for t in range(apps)], log, first=first)
            try:
                warm(w, rng, 60)
                freezing(w, rng, lambda t, verb: t == apps and {"get": 1, "free": 2, "load": 0.3}.get(verb, 0), 0.3, (10, 20, 40), 0.2)
            finally:
                w.close()

        return go

    v.run("the collector freezes on its way", (chain(s) for s in range(n(5000))))

    def anywhere(seed):
        def go(log):
            rng = random.Random(500_000 + seed)
            w = random_world(rng, 90_000 + seed, log)
            try:
                warm(w, rng, rng.choice((0, 30, 80)))
                freezing(w, rng, lambda _, verb: 6 if verb in ("free", "take", "put", "get", "swap") else 1, rng.choice((0.02, 0.05, 0.1)))
            finally:
                w.close()

        return go

    v.run("threads freeze anywhere", (anywhere(s) for s in range(n(5000))))

    def chaos(seed):
        def go(log):
            rng = random.Random(200_000 + seed)
            w = random_world(rng, 50_000 + seed, log)
            try:
                warm(w, rng, rng.choice((0, 30, 80)))
                wander(w, rng, rng.choice((0.0, 0.5, 0.8, 0.95)))
            finally:
                w.close()

        return go

    v.run("chaos", (chaos(s) for s in range(n(2500))))

    def turns(seed):
        def go(log):
            rng = random.Random(300_000 + seed)
            apps = rng.randint(1, 4)
            w = World(sol, apps, 16, [app(seed * 10 + t, None) for t in range(apps)], log, busy=True, first=first)
            try:
                warm(w, rng, 100)
                while len(w.waste) < 4 or w.req[w.boss]:
                    for t in w.enabled():
                        w.step(t)
            finally:
                w.close()
                del log[:-400]

        return go

    v.run("everybody takes turns", (turns(s) for s in range(n(150))))
    return v.result()
