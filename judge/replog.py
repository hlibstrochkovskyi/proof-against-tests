import random
import re

from .core import Broken, Dead, Verdict

RULES = ["R0", "R1", "R2", "R3", "R4"]
TEXT = re.compile(r"[A-Za-z0-9_:,.=/+-]{1,100000}$")


class Cluster:
    def __init__(self, sol, n, log, rng):
        self.sol, self.n, self.log, self.rng = sol, n, log, rng
        self.procs = [None] * (n + 1)
        self.blob = ["-"] * (n + 1)
        self.lists = [[] for _ in range(n + 1)]
        self.longest = []
        self.accepted = {}
        self.net = []  # (from, to, payload)
        self.group = [0] * (n + 1)
        self.fresh = 0
        for i in range(1, n + 1):
            self.start(i)

    def up(self):
        return [i for i in range(1, self.n + 1) if self.procs[i]]

    def start(self, i):
        self.procs[i] = self.sol.spawn()
        self.lists[i] = []
        self.ask(i, f"start {i} {self.n} {self.blob[i]}")

    def crash(self, i):
        self.log.append(f"node {i} CRASHES")
        self.procs[i].kill()
        self.procs[i] = None

    def ask(self, i, req, cut=None):
        """Runs one request on node i. With `cut`, the node crashes after that many actions."""
        res = self.procs[i].ask(req)
        self.log.append(f"node {i} <- {req[:150]} => {res[:200]}")
        acts = [] if res == "-" else res.split(";")
        answers = [a for a in acts if a in ("accept", "refuse")]
        if len(answers) != (1 if req.startswith("propose ") else 0):
            raise Broken("R4", f"node {i} answered {req.split(' ')[0]!r} with {answers or 'neither accept nor refuse'}")
        if "accept" in answers:
            # The promise exists as soon as the node takes the value, even if it crashes right after.
            v = req.split(" ")[1]
            self.accepted[v] = self.accepted.get(v, 0) + 1
        for k, act in enumerate(acts):
            if cut == k:
                self.crash(i)
                return None
            self.act(i, act)
        return answers[0] if answers else None

    def act(self, i, act):
        verb, _, rest = act.partition(" ")
        if verb == "send":
            to, _, payload = rest.partition(" ")
            if not to.isdigit() or not 1 <= int(to) <= self.n or int(to) == i or not TEXT.match(payload):
                raise Dead(f"bad action {act[:80]!r}")
            self.net.append((i, int(to), payload))
        elif verb == "persist" and TEXT.match(rest):
            self.blob[i] = rest
        elif verb == "commit" and TEXT.match(rest):
            mine = self.lists[i]
            mine.append(rest)
            at = len(mine) - 1
            if at < len(self.longest):
                if self.longest[at] != rest:
                    raise Broken("R1", f"node {i} commits {rest} at place {at + 1}, another node committed {self.longest[at]} there")
                return
            self.longest.append(rest)
            if self.longest.count(rest) > self.accepted.get(rest, 0):
                raise Broken("R2", f"{rest} was accepted {self.accepted.get(rest, 0)} times, but committed {self.longest.count(rest)} times")
        elif act not in ("accept", "refuse"):
            raise Dead(f"bad action {act[:80]!r}")

    def deliver(self, k, keep=False, cut=None):
        src, dst, payload = self.net[k]
        if not keep:
            self.net[k] = self.net[-1]
            self.net.pop()
        if self.procs[dst] and self.group[src] == self.group[dst]:
            self.ask(dst, f"recv {src} {payload}", cut)

    def flush(self):
        budget = 4000
        while self.net:
            src, dst, payload = self.net.pop(0)
            if self.procs[dst]:
                self.ask(dst, f"recv {src} {payload}")
            budget -= 1
            if budget == 0:
                raise Broken("R3", "messages never stop although nothing happens")

    def value(self):
        self.fresh += 1
        return f"v{self.fresh}"

    def heal(self):
        self.log.append("--- the faults stop ---")
        self.group = [0] * (self.n + 1)
        down = [i for i in range(1, self.n + 1) if not self.procs[i]]
        for i in self.rng.sample(down, self.rng.randint(max(0, len(down) - self.n // 2), len(down))):
            self.start(i)
        order = self.up()
        self.rng.shuffle(order)
        want = None
        for k in range(30):
            self.flush()
            for i in self.up():
                self.ask(i, "beat")
            self.flush()
            if want and all(want in self.lists[i] for i in self.up()):
                return
            if want and k % 6 != 5:
                continue
            for i in self.up():
                v = self.value()
                if self.ask(i, f"propose {v}") == "accept":
                    want = v
                    break
            else:
                self.ask(order[k % len(order)], "timeout")
        raise Broken("R3", "30 calm rounds passed and a new value was not committed on every running node")

    def close(self):
        for p in self.procs:
            if p:
                p.kill()


def judge(sol, scale=1.0):
    v = Verdict("replog", RULES)
    n = lambda k: max(1, int(k * scale))

    def calm(size, seed):
        def go(log):
            rng = random.Random(seed)
            c = Cluster(sol, size, log, rng)
            try:
                for _ in range(3):
                    c.heal()
            finally:
                c.close()

        return go

    v.run("calm cluster", [calm(size, s) for size in (3, 5) for s in range(n(10))])

    def storm(size, steps, base, mood):
        def episode(seed):
            def go(log):
                rng = random.Random(base + seed)
                c = Cluster(sol, size, log, rng)
                p_loss = rng.choice((0.0, 0.05, 0.2)) if mood != "slow" else 0.0
                p_twice = rng.choice((0.0, 0.1, 0.3))
                p_crash = rng.choice((0.0, 0.01, 0.04, 0.08)) if mood != "slow" else 0.0
                fifo = rng.random() < 0.4
                try:
                    for _ in range(steps):
                        r = rng.random()
                        up = c.up()
                        down = [i for i in range(1, size + 1) if i not in up]
                        cut = rng.randint(0, 4) if rng.random() < p_crash and len(up) > 1 else None
                        if down and rng.random() < 0.15:
                            c.start(rng.choice(down))
                        elif c.net and r < 0.62:
                            k = 0 if fifo else rng.randrange(len(c.net))
                            if rng.random() < p_loss:
                                c.net.pop(k)
                            else:
                                c.deliver(k, rng.random() < p_twice, cut)
                        elif not up:
                            continue
                        elif r < 0.70:
                            c.ask(rng.choice(up), "timeout", cut)
                        elif r < 0.82:
                            c.ask(rng.choice(up), "beat", cut)
                        elif r < 0.96:
                            val = c.value()
                            some = up if rng.random() < 0.7 else [rng.choice(up)]
                            for i in some:
                                if c.procs[i]:
                                    c.ask(i, f"propose {val}", cut)
                        elif mood == "split":
                            c.group = [rng.randint(0, 1) for _ in range(size + 1)] if rng.random() < 0.6 else [0] * (size + 1)
                            c.log.append(f"network groups: {c.group[1:]}")
                    c.heal()
                finally:
                    c.close()

            return go

        return episode

    for size in (3, 5):
        for mood, count in (("rough", 1500), ("split", 1500), ("slow", 500)):
            v.run(f"{size} nodes, {mood} network", (storm(size, 120 if size == 3 else 180, size * 100_000, mood)(s) for s in range(n(count if size == 3 else count // 2))))

    def usurp(size):
        """Leaders get replaced again and again with entries on a minority: the hard case for commit rules."""

        def episode(seed):
            def go(log):
                rng = random.Random(900_000 + seed)
                c = Cluster(sol, size, log, rng)
                try:
                    for _ in range(rng.randint(4, 9)):
                        up = c.up()
                        lead = rng.choice(up)
                        c.ask(lead, "timeout")
                        for _ in range(rng.choice((1, 2, 2))):
                            now, c.net = c.net, []
                            for src, dst, payload in now:
                                if c.procs[dst] and rng.random() < 0.85:
                                    c.ask(dst, f"recv {src} {payload}")
                        for _ in range(rng.randint(0, 2)):
                            c.ask(lead, f"propose {c.value()}")
                        friends = set(rng.sample(range(1, size + 1), rng.randint(1, size // 2 + 1))) | {lead}
                        for _ in range(rng.randint(0, 5)):
                            if rng.random() < 0.5:
                                c.ask(lead, "beat")
                            now, c.net = c.net, []
                            for src, dst, payload in now:
                                if c.procs[dst] and dst in friends and src in friends:
                                    c.ask(dst, f"recv {src} {payload}")
                                elif rng.random() < 0.1:
                                    c.net.append((src, dst, payload))
                        if rng.random() < 0.6 and len(c.up()) > 1:
                            c.crash(lead)
                        for i in range(1, size + 1):
                            if not c.procs[i] and rng.random() < 0.6:
                                c.start(i)
                        if not c.up():
                            c.start(rng.randint(1, size))
                    c.heal()
                finally:
                    c.close()

            return go

        return episode

    def comeback(size):
        """Raft's Figure 8: an entry of an old term reaches a majority, then an older rival comes back."""

        def episode(seed):
            def go(log):
                rng = random.Random(700_000 + seed)
                c = Cluster(sol, size, log, rng)

                def talk(group, rounds):
                    for _ in range(rounds):
                        now, c.net = c.net, []
                        for src, dst, payload in now:
                            if src in group and dst in group and c.procs[dst]:
                                c.ask(dst, f"recv {src} {payload}")

                def rule(lead, group, times):
                    """`lead` runs for leader inside `group`."""
                    c.net = []
                    for _ in range(times):
                        c.ask(lead, "timeout")
                        talk(group, 2)
                    c.net = []

                try:
                    ids = list(range(1, size + 1))
                    rng.shuffle(ids)
                    a, b, rest = ids[0], ids[1], ids[2:]
                    rule(a, set(ids), 1)
                    c.ask(a, f"propose {c.value()}")
                    if size == 5:
                        c.ask(a, "beat")
                        talk({a, rest[0]}, rng.randint(1, 2))
                    c.crash(a)
                    rule(b, {b, *rest[-(size // 2):]}, rng.randint(1, 2))
                    c.ask(b, f"propose {c.value()}")
                    c.crash(b)
                    c.start(a)
                    rule(a, {a, *rest}, rng.randint(1, 3))
                    c.ask(a, "beat")
                    talk({a, *rest[: size // 2]}, rng.randint(2, 6))
                    if rng.random() < 0.3:
                        c.ask(a, "beat")
                        talk({a, *rest[: size // 2]}, 2)
                    c.crash(a)
                    c.start(b)
                    rule(b, {b, *rest}, rng.randint(1, 4))
                    c.ask(b, f"propose {c.value()}")
                    c.heal()
                finally:
                    c.close()

            return go

        return episode

    v.run("3 nodes, an old rival returns", (comeback(3)(s) for s in range(n(800))))
    v.run("5 nodes, an old rival returns", (comeback(5)(s) for s in range(n(800))))
    v.run("3 nodes, leaders replaced", (usurp(3)(s) for s in range(n(3000))))
    v.run("5 nodes, leaders replaced", (usurp(5)(s) for s in range(n(4000))))
    return v.result()
