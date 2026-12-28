MUTANTS = {
    "treats unknown as undone": "R2",
    "sends before persisting": "R2",
    "pays after one confirmation": "R3",
    "forgets an abort on a crash": "R4",
    "obeys an abort after booking": "R1",
    "changes its mind after a restart": "R6",
    "forgets a payment on its way": "R2",
    "never retries": "R7",
}
SERVICES = ("hotel", "flight", "card")


class Reference:
    """States per service: n not asked, a asked, h held, x surely not held any more."""

    def __init__(self, bug=None):
        self.bug = bug

    def kill(self):
        pass

    def ask(self, line):
        part = line.split(" ")
        if part[0] == "start":
            self.s, self.goal, self.over = dict.fromkeys(SERVICES, "n"), "b", "-"
            self.saved = None
            if part[1] != "-":
                states, self.goal, self.over = part[1].split(":")
                self.s = dict(zip(SERVICES, states))
                self.saved = part[1]
                if self.bug == "changes its mind after a restart" and self.over == "b":
                    return "finish failed"
            return self.go(True)
        if part[0] == "abort":
            if (self.s["card"] == "n" and self.over == "-") or self.bug == "obeys an abort after booking":
                self.goal, self.over = "f", "-"
            elif self.bug == "forgets a payment on its way" and self.s["card"] == "a":
                self.goal, self.s["card"] = "f", "x"
            return self.go(False)
        if part[0] == "timer":
            return self.go(self.bug != "never retries")
        _, svc, op, res = part
        if self.s[svc] == "a":
            if res == "held":
                self.s[svc] = "h"
            elif res in ("refused", "undone") or (res == "unknown" and self.bug == "treats unknown as undone" and self.goal == "f"):
                self.s[svc] = "x"
        elif self.s[svc] == "h" and res == "undone":
            self.s[svc] = "x"
        return self.go(True)

    def go(self, retry):
        s = self.s
        send = []
        fresh = []
        if "x" in s.values():
            self.goal = "f"
        if self.goal == "b":
            ready = s["hotel"] == s["flight"] == "h" or (self.bug == "pays after one confirmation" and "h" in s.values())
            want = ["card"] if ready else ["hotel", "flight"]
            for svc in want:
                if s[svc] == "n":
                    s[svc] = "a"
                    fresh.append(svc)
                if s[svc] == "a" and (retry or svc in fresh):
                    send.append(f"send {svc} take")
            if set(s.values()) == {"h"}:
                self.over = "b"
        else:
            for svc in SERVICES:
                # An unanswered `take` may still arrive, so first find out what became of it.
                if s[svc] == "a":
                    send.append(f"send {svc} take" if self.bug != "treats unknown as undone" else f"send {svc} undo")
                elif s[svc] == "h":
                    send.append(f"send {svc} undo")
            if not set(s.values()) & {"a", "h"}:
                self.over = "f"
                send = []
            elif not retry and not fresh and self.saved and self.saved.split(":")[1] == "f":
                send = []
        blob = "".join(s[x] for x in SERVICES) + f":{self.goal if self.bug != 'forgets an abort on a crash' or 'x' in s.values() else 'b'}:{self.over}"
        save = [f"persist {blob}"] if blob != self.saved else []
        self.saved = blob
        end = {"b": ["finish booked"], "f": ["finish failed"], "-": []}[self.over]
        if self.over != "-":
            send = []
        if self.bug == "sends before persisting":
            return ";".join(send + save + end) or "-"
        return ";".join(save + send + end) or "-"
