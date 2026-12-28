"""Raft without snapshots. The log starts with a no-op per term, which is never shown to the client."""

MUTANTS = {
    "commits entries of older terms by counting": "R1",
    "sends its vote before persisting it": "R1",
    "an old append cuts the log": "R1",
    "votes without comparing logs": "R1",
    "counts a repeated vote twice": "R1",
    "does not persist entries": "R1",
    "never looks further back": "R3",
}


class Reference:
    def __init__(self, bug=None):
        self.bug = bug

    def kill(self):
        pass

    def ask(self, line):
        verb, _, rest = line.partition(" ")
        self.out = []
        self.dirty = False
        self.mail = []
        getattr(self, "on_" + verb)(*rest.split(" ")) if rest else getattr(self, "on_" + verb)()
        save = [f"persist {self.blob()}"] if self.dirty else []
        if self.bug == "sends its vote before persisting it":
            return ";".join(self.mail + save + self.out) or "-"
        return ";".join(save + self.mail + self.out) or "-"

    def blob(self):
        log = self.log if self.bug != "does not persist entries" else self.log[: self.commit]
        return f"{self.term}:{self.vote}:" + ",".join(f"{t}={v}" for t, v in log)

    def on_start(self, me, n, blob):
        self.me, self.n = int(me), int(n)
        self.peers = [i for i in range(1, self.n + 1) if i != self.me]
        self.term, self.vote, self.log = 0, 0, []
        if blob != "-":
            term, vote, log = blob.split(":")
            self.term, self.vote = int(term), int(vote)
            self.log = [(int(e.split("=")[0]), e.split("=")[1]) for e in log.split(",") if e]
        self.role, self.commit = "follower", 0

    def last(self):
        return (self.log[-1][0] if self.log else 0, len(self.log))

    def send(self, to, *parts):
        self.mail.append(f"send {to} " + ":".join(map(str, parts)))

    def newer(self, term):
        if term > self.term:
            self.term, self.vote, self.role, self.dirty = term, 0, "follower", True

    def on_timeout(self):
        if self.role == "leader":
            return
        self.term += 1
        self.vote, self.role, self.votes, self.dirty = self.me, "candidate", {self.me}, True
        for p in self.peers:
            self.send(p, "ask", self.term, *self.last())

    def on_beat(self):
        if self.role == "leader":
            for p in self.peers:
                self.append_to(p)

    def append_to(self, p):
        at = self.next[p]
        prev = self.log[at - 1][0] if at else 0
        self.send(p, "app", self.term, at, prev, self.commit, ",".join(f"{t}={v}" for t, v in self.log[at:]))

    def on_propose(self, value):
        if self.role != "leader":
            self.out.append("refuse")
            return
        self.out.append("accept")
        self.log.append((self.term, value))
        self.dirty = True
        self.on_beat()

    def advance(self):
        for k in range(len(self.log), self.commit, -1):
            if self.log[k - 1][0] != self.term and self.bug != "commits entries of older terms by counting":
                break
            if 1 + sum(m >= k for m in self.match.values()) > self.n // 2:
                self.apply(k)
                break

    def apply(self, upto):
        while self.commit < min(upto, len(self.log)):
            value = self.log[self.commit][1]
            self.commit += 1
            if value != "-":
                self.out.append(f"commit {value}")

    def on_recv(self, src, payload):
        src = int(src)
        kind, term, *arg = payload.split(":")
        term = int(term)
        self.newer(term)
        if kind == "ask":
            theirs = (int(arg[0]), int(arg[1]))
            fine = theirs >= self.last() or self.bug == "votes without comparing logs"
            if term == self.term and self.vote in (0, src) and fine and self.role == "follower":
                self.vote, self.dirty = src, True
                self.send(src, "yes", self.term)
        elif kind == "yes" and term == self.term and self.role == "candidate":
            self.votes.add(src if self.bug != "counts a repeated vote twice" else -len(self.votes))
            if len(self.votes) > self.n // 2:
                self.role = "leader"
                self.next = {p: len(self.log) for p in self.peers}
                self.match = {p: 0 for p in self.peers}
                if self.bug != "commits entries of older terms by counting":
                    self.log.append((self.term, "-"))
                    self.dirty = True
                self.on_beat()
        elif kind == "app":
            if term < self.term:
                self.send(src, "no", self.term, 0)
                return
            self.role = "follower"
            at, prev, commit = int(arg[0]), int(arg[1]), int(arg[2])
            new = [(int(e.split("=")[0]), e.split("=")[1]) for e in arg[3].split(",") if e]
            if at > len(self.log) or (at and self.log[at - 1][0] != prev):
                self.send(src, "no", self.term, min(at - 1, len(self.log)))
                return
            for k, e in enumerate(new):
                if at + k < len(self.log) and self.log[at + k][0] == e[0]:
                    continue
                self.log[at + k :] = new[k:]
                self.dirty = True
                break
            if self.bug == "an old append cuts the log" and len(self.log) > at + len(new):
                del self.log[at + len(new) :]
                self.dirty = True
            self.send(src, "ok", self.term, at + len(new))
            self.apply(min(commit, at + len(new)))
        elif kind == "ok" and term == self.term and self.role == "leader":
            self.match[src] = max(self.match[src], int(arg[0]))
            self.next[src] = max(self.next[src], self.match[src])
            before = self.commit
            self.advance()
            if self.commit > before:
                self.on_beat()
        elif kind == "no" and term == self.term and self.role == "leader":
            if self.bug != "never looks further back":
                self.next[src] = max(self.match[src], min(self.next[src], int(arg[0])))
            self.append_to(src)
