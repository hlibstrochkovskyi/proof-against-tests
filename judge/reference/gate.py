from ..core import Script

MUTANTS = {
    "a leaving waiter doesn't pass the lock on": "R2",
    "a leaving waiter ignores that it has the lock": "R2",
    "a leaving waiter stays in the queue": "R2",
    "new readers overtake": "R3",
    "sleeps without looking again": "R2",
    "wakes before changing the ticket": "R2",
    "lets in one reader at a time": "R2",
    "writers ignore readers": "R1",
    "wakes on every unlock": "R6",
    "spins": "R5",
}

STATE = 0


class Lock:
    """Everything in one word: a queue of six thread numbers, who of them writes, who holds the lock and how."""

    def __init__(self, word):
        self.queue = [q for k in range(6) if (q := word >> 3 * k & 7)]
        self.writes = {i for i in range(1, 7) if word >> 17 + i & 1}
        self.holders = {i for i in range(1, 7) if word >> 23 + i & 1}
        self.writing = word >> 30 & 1

    def word(self):
        out = self.writing << 30
        for k, q in enumerate(self.queue):
            out |= q << 3 * k
        for i in self.queue:
            out |= (i in self.writes) << 17 + i
        for i in self.holders:
            out |= 1 << 23 + i
        return out

    def fits(self, write, bug=None):
        return not self.writing and (not write or not self.holders or bug == "writers ignore readers")

    def enter(self, i, write):
        self.holders.add(i)
        self.writing = int(write)

    def admit(self, bug):
        """Lets in as many waiters as fit, in order."""
        came = []
        while self.queue and self.fits(self.queue[0] in self.writes, bug):
            i = self.queue.pop(0)
            self.enter(i, i in self.writes)
            came.append(i)
            if bug == "lets in one reader at a time":
                break
        return came


class Reference(Script):
    def main(self):
        me = int((yield).split(" ")[1])
        answer = "done"
        while True:
            req = yield answer
            answer = "done"
            if req == "unlock":
                yield from self.leave(me)
            else:
                answer = yield from self.lock(me, req == "lock_write")

    def change(self, edit):
        """Edits the state in one atomic step. `edit` changes a Lock and returns the result."""
        while True:
            old = int((yield f"load {STATE}"))
            lock = Lock(old)
            out = edit(lock)
            if out is None or int((yield f"cas {STATE} {old} {lock.word()}")) == old:
                return out

    def lock(self, me, write):
        def arrive(lock):
            if lock.fits(write, self.bug) and (not lock.queue or (self.bug == "new readers overtake" and not write)):
                lock.enter(me, write)
                return "in"
            lock.queue.append(me)
            if write:
                lock.writes.add(me)
            return "queued"

        if (yield from self.change(arrive)) == "in":
            return "done"
        while True:
            if self.bug == "sleeps without looking again":
                inside = me in Lock(int((yield f"load {STATE}"))).holders
                ticket = yield f"load {me}"
            else:
                ticket = yield f"load {me}"
                inside = me in Lock(int((yield f"load {STATE}"))).holders
            if inside:
                return "done"
            if self.bug != "spins" and (yield f"wait {me} {ticket}") == "cancel":
                return (yield from self.quit(me))

    def quit(self, me):
        def go(lock):
            if me in lock.holders:
                return None
            if self.bug != "a leaving waiter stays in the queue":
                lock.queue.remove(me)
            return [] if self.bug == "a leaving waiter doesn't pass the lock on" else lock.admit(self.bug)

        came = yield from self.change(go)
        if came is None:
            return "gave_up" if self.bug == "a leaving waiter ignores that it has the lock" else "done"
        yield from self.ring(came)
        return "gave_up"

    def leave(self, me):
        def go(lock):
            lock.holders.discard(me)
            lock.writing = 0
            return lock.admit(self.bug)

        came = yield from self.change(go)
        yield from self.ring(came)
        if self.bug == "wakes on every unlock":
            yield f"wake {me} 1"

    def ring(self, came):
        for i in came:
            if self.bug == "wakes before changing the ticket":
                yield f"wake {i} 1"
                yield f"add {i} 1"
            else:
                yield f"add {i} 1"
                yield f"wake {i} 1"
