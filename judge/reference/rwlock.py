from ..core import Script

MUTANTS = {
    "sleeps without looking again": "R2",
    "wakes before changing the ticket": "R2",
    "wakes one reader instead of all": "R2",
    "readers ignore waiting writers": "R4",
    "wakes on every unlock": "R6",
    "waiting readers are forgotten": "R2",
    "writer ignores readers": "R1",
    "spins": "R5",
}

READERS = (1 << 10) - 1
WAITER = 1 << 10  # one waiting writer
WAITERS = READERS << 10
HELD = 1 << 30
SLEEPY = 1 << 31  # some reader may be asleep
STATE, WRITER, READER = 0, 1, 2


class Reference(Script):
    def main(self):
        req = yield
        while True:
            yield from getattr(self, req)()
            req = yield "done"

    def load(self, w):
        return int((yield f"load {w}"))

    def cas(self, w, old, new):
        return int((yield f"cas {w} {old} {new}")) == old

    def shut(self, s):
        return s & HELD or (s & WAITERS and self.bug != "readers ignore waiting writers")

    def lock_read(self):
        while True:
            s = yield from self.load(STATE)
            if not self.shut(s):
                if (yield from self.cas(STATE, s, s + 1)):
                    return
                continue
            if self.bug == "spins":
                continue
            ticket = yield from self.load(READER)
            if not s & SLEEPY and self.bug != "waiting readers are forgotten":
                if not (yield from self.cas(STATE, s, s | SLEEPY)):
                    continue
            s = yield from self.load(STATE)
            if self.shut(s) and (s & SLEEPY or self.bug == "waiting readers are forgotten"):
                yield f"wait {READER} {ticket}"

    def lock_write(self):
        if (yield from self.cas(STATE, 0, HELD)):
            return
        yield f"add {STATE} {WAITER}"
        while True:
            s = yield from self.load(STATE)
            if not s & HELD and (not s & READERS or self.bug == "writer ignores readers"):
                if (yield from self.cas(STATE, s, (s - WAITER) | HELD)):
                    return
                continue
            ticket = yield from self.load(WRITER)
            if self.bug != "sleeps without looking again":
                s = yield from self.load(STATE)
            if s & HELD or s & READERS:
                yield f"wait {WRITER} {ticket}"

    def ring(self, w, n):
        if self.bug == "wakes before changing the ticket":
            yield f"wake {w} {n}"
            yield f"add {w} 1"
        else:
            yield f"add {w} 1"
            yield f"wake {w} {n}"

    def unlock_read(self):
        while True:
            s = yield from self.load(STATE)
            if (yield from self.cas(STATE, s, s - 1)):
                break
        if (s - 1) & READERS == 0 and (s & WAITERS or self.bug == "wakes on every unlock"):
            yield from self.ring(WRITER, 1)

    def unlock_write(self):
        while True:
            s = yield from self.load(STATE)
            new = s & ~HELD
            if not s & WAITERS:
                new &= ~SLEEPY
            if (yield from self.cas(STATE, s, new)):
                break
        if s & WAITERS:
            yield from self.ring(WRITER, 1)
        elif s & SLEEPY or self.bug == "wakes on every unlock":
            yield from self.ring(READER, 1 if self.bug == "wakes one reader instead of all" else 99)
