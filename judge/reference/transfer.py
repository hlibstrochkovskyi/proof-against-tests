from ..core import Script

MUTANTS = {
    "no re-read of the transfer before touching an account": "R2",
    "rejects on the transfer record alone": "R2",
    "replies before cleaning up": "R6",
    "never cleans up": "R6",
    "says done after the debit": "R2",
    "no mark in the account": "R2",
    "rejects without looking twice": "R4",
}


class Reference(Script):
    def main(self):
        req = yield
        while True:
            _, tid, src, dst, amount = req.split()
            ans = yield from self.move(tid, "acct:" + src, "acct:" + dst, int(amount))
            req = yield "reply " + ans

    def read(self, key):
        res = yield "get " + key
        _, version, value = res.split(" ", 2)
        bal, *marks = value.split(" ")
        return version, int(bal), marks

    def write(self, key, version, bal, marks):
        res = yield f"cas {key} {version} " + " ".join([str(bal), *marks])
        return res == "ok"

    def unmark(self, key, mark):
        while True:
            version, bal, marks = yield from self.read(key)
            if mark not in marks:
                return
            marks.remove(mark)
            if (yield from self.write(key, version, bal, marks)):
                return

    def move(self, tid, src, dst, amount):
        bug = self.bug
        x = "xfer:" + tid
        while True:
            seen = yield "get " + x
            if seen == "none":
                yield f"cas {x} 0 pending"
                continue
            _, version, state = seen.split(" ")
            if state == "pending":
                av, bal, marks = yield from self.read(src)
                if "-" + tid in marks:
                    yield f"cas {x} {version} debited"
                    continue
                if "!" + tid in marks:
                    yield f"cas {x} {version} rejected"
                    continue
                if bug != "no re-read of the transfer before touching an account":
                    if (yield "get " + x) != seen:
                        continue
                if bal < amount or (bug == "rejects without looking twice" and marks):
                    if bug == "rejects on the transfer record alone":
                        yield f"cas {x} {version} rejected"
                    else:
                        yield from self.write(src, av, bal, [*marks, "!" + tid])
                elif bug == "no mark in the account":
                    if (yield from self.write(src, av, bal - amount, marks)):
                        yield f"cas {x} {version} debited"
                else:
                    yield from self.write(src, av, bal - amount, [*marks, "-" + tid])
            elif state == "debited":
                if bug == "says done after the debit":
                    return "done"
                bv, bal, marks = yield from self.read(dst)
                if "+" + tid in marks:
                    yield f"cas {x} {version} credited"
                    continue
                if (yield "get " + x) != seen:
                    continue
                yield from self.write(dst, bv, bal + amount, [*marks, "+" + tid])
            else:
                ans = "done" if state == "credited" else "rejected"
                if bug not in ("never cleans up", "replies before cleaning up"):
                    if state == "credited":
                        yield from self.unmark(src, "-" + tid)
                        yield from self.unmark(dst, "+" + tid)
                    else:
                        yield from self.unmark(src, "!" + tid)
                return ans
