from ..core import Script

MUTANTS = {
    "overwritten values are not marked": "R1",
    "written values are not marked": "R1",
    "two handshakes instead of three": "R1",
    "roots are scanned while some apps still write without marking": "R1",
    "marks before every app has reported its roots": "R1",
    "new objects start unmarked": "R1",
    "one pass over the heap": "R1",
    "treats a half-made object as garbage": "R1",
    "clears the mark after freeing": "R2",
    "marks stay forever": "R2",
    "waits without a pause": "R5",
    "apps wait for the collector": "R4",
}

PHASE, ACK, MARK = 0, 0, 10
BLANK, WHITE, MARKED = 0, 1, 2


class Reference(Script):
    """Marks from a snapshot, after three handshakes with every app, as in Doligez, Leroy and Gonthier.

    Phase 4k+1: writes mark the old and the new value. 4k+2: the same, and by the end of it no write is left that
    raced with an unmarked one. 4k+3: apps mark what they hold, then the heap is scanned. 4k: idle.
    """

    def main(self):
        first = (yield).split(" ")
        if first[0] == "app":
            yield from self.app(int(first[1]))
        else:
            yield from self.collector(int(first[1]), int(first[2]))

    def shade(self, o):
        if o:
            yield f"cas {MARK + o} {WHITE} {MARKED}"

    def app(self, me):
        phase, held = 0, set()
        verb, *arg = (yield "done").split(" ")
        while True:
            now = int((yield f"load {PHASE}"))
            while self.bug == "apps wait for the collector" and now % 4 == 3:
                now = int((yield f"load {PHASE}"))
            if now != phase:
                if verb == "drop":
                    held.discard(int(arg[0]))
                if now % 4 == 3:
                    for o in sorted(held):
                        yield from self.shade(o)
                phase = now
                yield f"store {ACK + me} {phase}"
            answer = "done"
            if verb == "read":
                v = int((yield f"get {arg[0]} {arg[1]}"))
                if v > 1:
                    held.add(v)
                answer = f"done {v}"
            elif verb == "write":
                if phase % 4 and self.bug != "written values are not marked":
                    yield from self.shade(int(arg[2]))
                if phase % 4 and self.bug != "overwritten values are not marked":
                    yield from self.shade(int((yield f"get {arg[0]} {arg[1]}")))
                yield f"put {arg[0]} {arg[1]} {arg[2]}"
            elif verb == "new":
                o = int((yield "take"))
                white = phase % 4 == 0 or self.bug == "new objects start unmarked"
                yield f"store {MARK + o} {WHITE if white else MARKED}"
                held.add(o)
                answer = f"done {o}"
            elif verb == "drop":
                held.discard(int(arg[0]))
            verb, *arg = (yield answer).split(" ")

    def shake(self, phase, apps):
        yield f"store {PHASE} {phase}"
        for i in range(1, apps + 1):
            while int((yield f"load {ACK + i}")) != phase:
                if self.bug != "waits without a pause":
                    yield "pause"

    def collector(self, apps, objects):
        cycle, everything = 0, range(1, objects + 1)
        yield "done"
        while True:
            if self.bug != "marks stay forever":
                for o in everything:
                    yield f"cas {MARK + o} {MARKED} {WHITE}"
            if self.bug != "roots are scanned while some apps still write without marking":
                yield from self.shake(4 * cycle + 1, apps)
                if self.bug != "two handshakes instead of three":
                    yield from self.shake(4 * cycle + 2, apps)
            if self.bug == "marks before every app has reported its roots":
                yield f"store {PHASE} {4 * cycle + 3}"
            else:
                yield from self.shake(4 * cycle + 3, apps)
            yield f"store {MARK + 1} {MARKED}"
            black, moved = set(), True
            while moved:
                moved = False
                for o in everything:
                    if o not in black and int((yield f"load {MARK + o}")) == MARKED:
                        black.add(o)
                        moved = self.bug != "one pass over the heap"
                        for f in (0, 1):
                            yield from self.shade(int((yield f"get {o} {f}")))
            dead = (WHITE, BLANK) if self.bug == "treats a half-made object as garbage" else (WHITE,)
            for o in everything:
                if int((yield f"load {MARK + o}")) in dead:
                    if self.bug == "clears the mark after freeing":
                        yield f"free {o}"
                        yield f"store {MARK + o} {BLANK}"
                    else:
                        yield f"store {MARK + o} {BLANK}"
                        yield f"free {o}"
            cycle += 1
            yield f"store {PHASE} {4 * cycle}"
            yield "done"
