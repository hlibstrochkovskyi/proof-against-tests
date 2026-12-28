import random
import re

from .core import Broken, Dead, Verdict

RULES = ["R0", "R1", "R2", "R3", "R4", "R5", "R6", "R7"]
SERVICES = ("hotel", "flight", "card")
TEXT = re.compile(r"[A-Za-z0-9_:,.=/+-]{1,1000}$")


class Trip:
    def __init__(self, sol, log, refuses):
        self.sol, self.log, self.refuses = sol, log, refuses
        self.state = dict.fromkeys(SERVICES, "new")
        self.blob = "-"
        self.net = []  # ("to", service, op) or ("back", service, op, result)
        self.result = None
        self.paid = False
        self.must_fail = False
        self.aborted = False
        self.proc = None
        self.start()

    def start(self, cut=None):
        self.proc = self.sol.spawn()
        self.ask(f"start {self.blob}", cut)

    def crash(self):
        self.log.append("the coordinator CRASHES")
        self.proc.kill()
        self.proc = None

    def ask(self, req, cut=None):
        if self.proc is None:
            return
        if req == "abort":
            self.aborted = True
        res = self.proc.ask(req)
        self.log.append(f"<- {req} => {res}")
        paid = self.paid
        acts = [] if res == "-" else res.split(";")
        for k, act in enumerate(acts):
            if cut == k:
                self.crash()
                return
            self.act(act)
        if req == "abort":
            if not paid and not self.paid and self.result is None:
                self.must_fail = True

    def act(self, act):
        part = act.split(" ")
        if part[0] == "send" and len(part) == 3 and part[1] in SERVICES and part[2] in ("take", "undo"):
            if part[1:] == ["card", "take"]:
                self.paid = True
                if self.state["hotel"] != "held" or self.state["flight"] != "held":
                    raise Broken("R3", f"charges the card while hotel is {self.state['hotel']} and flight is {self.state['flight']}")
            self.net.append(("to", part[1], part[2]))
        elif part[0] == "persist" and len(part) == 2 and TEXT.match(part[1]):
            self.blob = part[1]
        elif part[0] == "finish" and part[1:] in (["booked"], ["failed"]):
            if self.result not in (None, part[1]):
                raise Broken("R6", f"finished {self.result} and later {part[1]}")
            first = self.result is None
            self.result = part[1]
            self.settled()
            if first and self.result == "failed" and not self.aborted and "refused" not in self.state.values():
                raise Broken("R5", "failed, although nobody refused or aborted")
            if first and self.result == "booked" and self.must_fail:
                raise Broken("R4", "booked, although the customer aborted before the payment")
        else:
            raise Dead(f"bad action {act[:80]!r}")

    def settled(self):
        if self.result == "booked" and set(self.state.values()) != {"held"}:
            raise Broken("R1", f"the result is booked, but the services are {self.state}")
        if self.result == "failed" and "held" in self.state.values():
            raise Broken("R2", f"the result is failed, but the services are {self.state}")

    def deliver(self, k, keep=False, cut=None):
        m = self.net[k]
        if not keep:
            self.net[k] = self.net[-1]
            self.net.pop()
        if m[0] == "back":
            self.ask(f"recv {m[1]} {m[2]} {m[3]}", cut)
            return
        _, s, op = m
        st = self.state[s]
        if op == "take":
            if st == "new":
                st = self.state[s] = "refused" if s in self.refuses else "held"
            res = st
        else:
            if st == "held":
                st = self.state[s] = "undone"
            res = "unknown" if st == "new" else st
        self.log.append(f"{s} gets {op}, is {self.state[s]}, answers {res}")
        self.settled()
        self.net.append(("back", s, op, res))

    def close(self):
        if self.proc:
            self.proc.kill()


def judge(sol, scale=1.0):
    v = Verdict("saga", RULES)
    n = lambda k: max(1, int(k * scale))

    def end(t, rng, replay=()):
        t.log.append("--- the faults stop ---")
        if t.proc is None:
            t.start()
        for _ in range(40):
            while t.net:
                t.deliver(rng.randrange(len(t.net)))
            if t.result:
                break
            t.ask("timer")
        while t.net:
            t.deliver(rng.randrange(len(t.net)))
        if t.result is None:
            raise Broken("R7", "40 calm timers passed without a result")
        t.log.append("--- old copies arrive ---")
        for m in replay:
            t.net.append(m)
            t.deliver(len(t.net) - 1)
            while t.net:
                t.deliver(rng.randrange(len(t.net)))
        t.crash()
        t.start()
        for _ in range(3):
            t.ask("timer")
            while t.net:
                t.deliver(rng.randrange(len(t.net)))

    def ride(seed, mood):
        def go(log):
            rng = random.Random(seed)
            refuses = {s for s in SERVICES if rng.random() < 0.25} if rng.random() < 0.6 else set()
            t = Trip(sol, log, refuses)
            loss = rng.choice((0, 0.1, 0.4)) if mood != "calm" else 0
            twice = rng.choice((0, 0.2, 0.5)) if mood != "calm" else 0
            crash = rng.choice((0, 0.1, 0.25)) if mood == "wild" else 0
            abort = rng.randint(0, 25) if rng.random() < 0.6 else -1
            seen = []
            try:
                for k in range(rng.randint(5, 45)):
                    cut = rng.randint(0, 4) if rng.random() < crash else None
                    if t.proc is None:
                        if rng.random() < 0.6:
                            t.start(cut)
                    elif k == abort:
                        t.ask("abort", cut)
                    elif t.net and rng.random() < 0.65:
                        i = rng.randrange(len(t.net))
                        seen.append(t.net[i])
                        if rng.random() < loss:
                            t.net.pop(i)
                        else:
                            t.deliver(i, rng.random() < twice, cut)
                    else:
                        t.ask("timer", cut)
                old = [m for m in seen if m[0] == "to"] if mood != "calm" else []
                end(t, rng, rng.sample(old, min(len(old), 6)))
            finally:
                t.close()

        return go

    v.run("calm", (ride(s, "calm") for s in range(n(1000))))
    v.run("bad network", (ride(50_000 + s, "rough") for s in range(n(8000))))
    v.run("bad network and crashes", (ride(100_000 + s, "wild") for s in range(n(12000))))
    return v.result()
