"""A machine whose threads run one operation at a time, and ways to pick who runs next."""

from .core import Broken, Dead

M = 1 << 32


class Machine:
    """Subclasses add their own operations in `extra`, their requests in `next_request` and rules in `answered`."""

    LIMIT = 40

    def __init__(self, sol, threads, words, log):
        self.sol = sol
        self.log = log
        self.mem = [0] * words
        self.procs = [sol.spawn() for _ in range(threads)]
        self.op = [None] * threads
        self.req = [None] * threads
        self.steps = [0] * threads

    def name(self, t):
        return f"thread {t + 1}"

    def say(self, t, text):
        self.log.append(f"{self.name(t)} {text}")

    def begin(self, t, req):
        self.req[t] = req
        self.steps[t] = 0
        self.say(t, f"<- {req}")
        self.op[t] = self.procs[t].ask(req)

    def greet(self, t, req):
        """Runs a first request to its end, before anything else happens."""
        try:
            self.begin(t, req)
            while self.req[t]:
                Machine.step(self, t)
        except (Broken, Dead):
            self.close()
            raise

    def hear(self, t, res):
        self.op[t] = self.procs[t].ask(str(res))

    def step(self, t):
        """Starts the next request of a thread, or runs the one operation it asked for."""
        if len(self.log) > 20_000:
            del self.log[:10_000]
        if self.req[t] is None:
            self.begin(t, self.next_request(t))
            return
        op = self.op[t]
        verb, *rest = op.split(" ")
        if verb in self.FINAL:
            self.say(t, f": {op}")
            req, self.req[t], self.op[t] = self.req[t], None, None
            self.answered(t, req, verb, self.numbers(op, rest))
            return
        self.steps[t] += 1
        self.count(t)
        res = self.memory(op, verb, self.numbers(op, rest))
        if res is None:
            res = self.extra(t, op, verb, self.numbers(op, rest))
        if res is not None:
            self.say(t, f": {op} -> {res}")
            self.hear(t, res)

    def numbers(self, op, rest):
        if not all(x.isascii() and x.isdigit() and int(x) < M for x in rest):
            raise Dead(f"unknown operation {op!r}")
        return [int(x) for x in rest]

    def memory(self, op, verb, arg):
        size = {"load": 1, "store": 2, "cas": 3, "add": 2}.get(verb)
        if size is None:
            return None
        if len(arg) != size or arg[0] >= len(self.mem):
            raise Dead(f"unknown operation {op!r}")
        w, seen = arg[0], self.mem[arg[0]]
        if verb == "store":
            self.mem[w] = arg[1]
            return "ok"
        if verb == "cas" and seen == arg[1]:
            self.mem[w] = arg[2]
        if verb == "add":
            self.mem[w] = (seen + arg[1]) % M
        return seen

    def close(self):
        for p in self.procs:
            p.kill()


def wander(w, rng, sticky):
    """Random switches. `sticky` is the chance that a thread just goes on."""
    cur = None
    while en := w.enabled():
        if cur not in en or rng.random() > sticky:
            cur = rng.choice(en)
        w.step(cur)
    w.finish()


def ranked(w, rng, threads, changes, length):
    """The thread with the highest rank runs. A few times, at random moments, it drops to the lowest rank.

    That finds every bug that needs `changes` + 1 ordered events with a known minimum chance:
    https://www.microsoft.com/en-us/research/publication/a-randomized-scheduler-with-probabilistic-guarantees-of-finding-bugs/
    """
    rank = [rng.random() + 1 for _ in range(threads)]
    drops = {rng.randrange(length): -k for k in range(changes)}
    at = 0
    while en := w.enabled():
        t = max(en, key=lambda x: rank[x])
        if at in drops:
            rank[t] = drops[at]
        w.step(t)
        at += 1
    w.finish()


def freezing(w, rng, hot, chance, naps=(4, 15, 60, 250), switch=0.1):
    """Threads freeze right after a step while the others go on for a while.

    `hot` says how much likelier that is after the step that thread `t` is about to take.
    """
    until, now, cur = {}, 0, None
    while en := w.enabled():
        awake = [t for t in en if until.get(t, 0) <= now] or [min(en, key=lambda t: until[t])]
        if cur not in awake or rng.random() < switch:
            cur = rng.choice(awake)
        heat = hot(cur, (w.op[cur] or "").split(" ")[0]) if cur >= 0 else 1
        w.step(cur)
        now += 1
        if rng.random() < chance * heat:
            until[cur] = now + rng.choice(naps)
    w.finish()
