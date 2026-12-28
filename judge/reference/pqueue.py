from ..core import Script

MUTANTS = {
    "builds on a slot that isn't safe yet": "R2",
    "answers before its slot is safe": "R2",
    "doesn't save the request itself": "R2",
    "counts a request that never got a slot": "R3",
    "forgets the last answer": "R3",
    "takes the newest value": "R1",
    "doesn't look if it won the slot": "R1",
    "guards the log with a lock": "R4",
    "saves everything it reads": "R5",
}

WHAT, SLOT, LOCK = 0, 200, 1000


class Reference(Script):
    """One shared log. A request takes effect when it wins the next free slot, and replaying the log gives the answers.

    Word WHAT + 40 * (thread - 1) + k says what the k-th request of a thread is. SLOT + p says whose request is p-th.
    """

    def main(self):
        _, me, _ = (yield).split(" ")
        self.me, self.at, self.count, self.last, self.items = int(me), 0, 0, 0, []
        yield from self.follow()
        if self.bug == "counts a request that never got a slot":
            while int((yield f"load {self.word(self.me, self.count)}")):
                self.count += 1
        if self.bug == "forgets the last answer":
            self.last = 0
        answer = f"ready {self.count} {self.last}"
        while True:
            req = yield answer
            yield from self.log(1 if req == "take" else int(req[4:]) + 1)
            answer = "done" if req != "take" else f"done {self.last}"

    def word(self, thread, k):
        return WHAT + 40 * (thread - 1) + k

    def follow(self):
        """Replays the log up to its first free slot."""
        while seen := int((yield f"load {SLOT + self.at}")):
            if self.bug == "saves everything it reads":
                yield f"save {SLOT + self.at}"
            thread, k = divmod(seen, 64)
            what = int((yield f"load {self.word(thread, k)}"))
            got = 0
            if what == 1:
                got = self.items.pop(-1 if self.bug == "takes the newest value" else 0) if self.items else 0
            else:
                self.items.append(what - 1)
            if thread == self.me:
                self.count, self.last = k + 1, got
            self.at += 1

    def log(self, what):
        k = self.count
        yield f"store {self.word(self.me, k)} {what}"
        if self.bug != "doesn't save the request itself":
            yield f"save {self.word(self.me, k)}"
        if self.bug == "guards the log with a lock":
            while int((yield f"cas {LOCK} 0 1")):
                pass
        while self.count == k:
            yield from self.follow()
            if self.count > k:
                break
            if self.at and self.bug != "builds on a slot that isn't safe yet":
                yield f"save {SLOT + self.at - 1}"
            seen = yield f"cas {SLOT + self.at} 0 {self.me * 64 + k}"
            if int(seen) == 0 or self.bug == "doesn't look if it won the slot":
                if self.bug != "answers before its slot is safe":
                    yield f"save {SLOT + self.at}"
                if int(seen):
                    self.count, self.last = k + 1, 0
                    break
                yield from self.follow()
        if self.bug == "guards the log with a lock":
            yield f"store {LOCK} 0"
