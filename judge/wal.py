import random
import re

from .core import Broken, Dead, Verdict

RULES = ["R0", "R1", "R2", "R3", "R4", "R5", "R6", "R7"]
NAME = re.compile(r"[a-z0-9.-]{1,12}$")


class File:
    def __init__(self):
        self.now = bytearray()
        self.past = [b""]  # every content since the last sync, oldest first

    def changed(self):
        self.past.append(bytes(self.now))

    def crash(self, rng, style):
        sizes = [len(p) for p in self.past]
        lo, hi = min(sizes), max(sizes)
        size = {"none": sizes[0], "all": sizes[-1]}.get(style) if style in ("none", "all") else rng.choice((lo, hi, sizes[-1], rng.randint(lo, hi)))
        out = bytearray(size)
        for at in range(0, size, 4):
            if style == "none":
                pick = self.past[0]
            elif style == "all":
                pick = self.past[-1]
            elif style == "late":  # new blocks at the end arrive, earlier ones don't
                pick = self.past[-1] if at >= size - 8 else self.past[0]
            elif style == "early":
                pick = self.past[-1] if at < lo + 8 else self.past[0]
            else:
                pick = rng.choice(self.past)
            block = pick[at : at + 4].ljust(4, b"\0")
            out[at : at + 4] = block[: size - at]
        f = File()
        f.now = out
        f.past = [bytes(out)]
        return f


class Disk:
    def __init__(self):
        self.names = {}
        self.history = [{}]  # name tables since the last syncdir
        self.written = 0

    def do(self, op):
        part = op.split(" ")
        verb, arg = part[0], part[1:]
        try:
            if verb == "syncdir" and not arg:
                self.history = [dict(self.names)]
                return "ok"
            if not all(NAME.match(a) for a in (arg if verb == "rename" else arg[:1])) or not arg:
                raise ValueError
            f = self.names.get(arg[0])
            if verb == "read" and len(arg) == 1:
                return "none" if f is None else "data " + (f.now.hex() or "-")
            if verb == "sync" and len(arg) == 1 and f:
                f.past = [bytes(f.now)]
                return "ok"
            if verb == "rename" and len(arg) == 2 and f:
                del self.names[arg[0]]
                self.names[arg[1]] = f
            elif verb == "unlink" and len(arg) == 1 and f:
                del self.names[arg[0]]
            elif verb in ("write", "trunc") and len(arg) == (3 if verb == "write" else 2):
                at = int(arg[1])
                data = bytes.fromhex(arg[2]) if verb == "write" else b""
                if not 0 <= at <= 65536:
                    raise ValueError
                if f is None:
                    f = self.names[arg[0]] = File()
                    self.history.append(dict(self.names))
                if verb == "trunc":
                    f.now = f.now[:at].ljust(at, b"\0")
                else:
                    self.written += len(data)
                    f.now = f.now.ljust(at, b"\0")
                    f.now[at : at + len(data)] = data
                f.changed()
                return "ok"
            else:
                raise ValueError
            self.history.append(dict(self.names))
            return "ok"
        except ValueError:
            raise Dead(f"bad operation {op[:80]!r}") from None

    def crash(self, rng):
        style = rng.choice(("none", "all", "late", "early", "mix", "mix", "mix"))
        names = rng.choice((self.history[0], self.history[-1], rng.choice(self.history)))
        d = Disk()
        d.written = self.written
        d.names = {n: f.crash(rng, style) for n, f in names.items()}
        d.history = [dict(d.names)]
        return d

    def size(self):
        return sum(len(f.now) for f in self.names.values())


class Cut(Exception):
    """Power fails here."""


class Machine:
    def __init__(self, sol, log, seed):
        self.sol = sol
        self.log = log
        self.rng = random.Random(seed)
        self.disk = Disk()
        self.proc = None
        self.model = {}
        self.acked = 0

    def ask(self, req, cut=None):
        """Runs one request. With `cut`, power fails after that many disk operations."""
        self.log.append(f"<- {req}")
        op = self.proc.ask(req)
        for n in range(201):
            if op.startswith("reply "):
                self.log.append(op)
                if self.disk.size() > 4096:
                    raise Broken("R5", f"the files take {self.disk.size()} bytes")
                return op[6:]
            if cut == n:
                raise Cut
            res = self.disk.do(op)
            self.log.append(f"{op[:90]} -> {res[:60]}")
            op = self.proc.ask(res)
        raise Broken("R7", f"{req!r} used more than 200 disk operations")

    def power_loss(self):
        self.log.append("POWER LOSS")
        self.stop()
        self.disk = self.disk.crash(self.rng)

    def stop(self):
        if self.proc:
            self.proc.kill()
            self.proc = None

    def open(self, cuts=()):
        for cut in (*cuts, None):
            self.proc = self.sol.spawn()
            try:
                try:
                    if self.ask("open", cut) != "ready":
                        raise Broken("R7", "open didn't answer `ready`")
                    return
                except Dead as d:
                    raise Broken("R7", f"open failed after a power loss: {d}") from None
            except Cut:
                self.power_loss()

    def dump(self, keys):
        out = {}
        for k in keys:
            res = self.ask(f"get {k}")
            if res.startswith("val "):
                out[k] = res[4:]
            elif res != "none":
                raise Dead(f"unknown reply {res!r}")
        return out

    def check(self, keys, allowed, rule):
        got = self.dump(keys)
        if got in allowed:
            return got
        want = allowed[0]
        bad = [k for k in keys if got.get(k) != want.get(k)]
        if len(allowed) > 1:
            whole = [k for k in keys if all(got.get(k) == a.get(k) for a in allowed) or any(got.get(k) == a.get(k) for a in allowed)]
            rule = "R2" if len(whole) == len(keys) else rule
        raise Broken(rule, ", ".join(f"{k} is {got.get(k)}, expected {' or '.join(str(a.get(k)) for a in allowed)}" for k in bad[:3]))

    def change(self, req, cut=None):
        new = dict(self.model)
        part = req.split(" ")
        pairs = [(part[1], part[2])] if part[0] == "put" else [(part[1], "-")] if part[0] == "del" else list(zip(part[2::2], part[3::2]))
        for k, val in pairs:
            new.pop(k, None)
            if val != "-":
                new[k] = val
        try:
            if self.ask(req, cut) != "ok":
                raise Dead("a change must answer `ok`")
            self.model = new
            return None
        except Cut:
            return new


def word(rng, n=8):
    return "".join(rng.choice("abcdefghijklmnopqrstuvwxyz0123456789") for _ in range(rng.randint(1, n)))


def a_change(rng, keys):
    r = rng.random()
    if r < 0.6:
        return f"put {rng.choice(keys)} {word(rng)}"
    if r < 0.75:
        return f"del {rng.choice(keys)}"
    some = rng.sample(keys, rng.randint(1, min(6, len(keys))))
    return f"batch {len(some)} " + " ".join(f"{k} {'-' if rng.random() < 0.2 else word(rng)}" for k in some)


def judge(sol, scale=1.0):
    v = Verdict("wal", RULES)
    n = lambda k: max(1, int(k * scale))

    def guarded(body, seed):
        def go(log):
            m = Machine(sol, log, seed)
            try:
                body(m, random.Random(seed))
            finally:
                m.stop()

        return go

    def plain(m, rng):
        keys = [word(rng, 4) + str(i) for i in range(6)]
        m.open()
        for _ in range(25):
            m.change(a_change(rng, keys))
        m.check(keys, [m.model], "R3")

    v.run("no power loss", [guarded(plain, s) for s in range(n(60))])

    def losses(rounds, before, open_cuts):
        def body(m, rng):
            keys = [word(rng, 4) + str(i) for i in range(rng.choice((2, 5, 9)))]
            m.open()
            for _ in range(rounds):
                for _ in range(rng.randint(0, before)):
                    m.change(a_change(rng, keys))
                pending = m.change(a_change(rng, keys), rng.randint(0, 6)) if rng.random() < 0.85 else None
                m.power_loss()
                m.open([rng.randint(0, 6) for _ in range(rng.randint(0, open_cuts))])
                allowed = [m.model] + ([pending] if pending is not None else [])
                m.model = m.check(keys, allowed, "R1")
                if rng.random() < 0.5:
                    m.power_loss()
                    m.open()
                    m.check(keys, [m.model], "R4")

        return body

    v.run("one power loss", (guarded(losses(1, 4, 0), s) for s in range(n(2500))))
    v.run("many power losses", (guarded(losses(5, 3, 0), 10_000 + s) for s in range(n(1500))))
    v.run("power loss while opening", (guarded(losses(3, 3, 3), 20_000 + s) for s in range(n(1500))))

    def long_life(m, rng):
        keys = [f"k{i}" for i in range(20)]
        m.open()
        for _ in range(3):
            base = m.disk.written
            for i in range(500):
                m.change(a_change(rng, keys) if rng.random() < 0.5 else f"put {rng.choice(keys)} {word(rng)}")
            mean = (m.disk.written - base) / 500
            if mean > 128:
                raise Broken("R6", f"{mean:.0f} bytes written per change")
            m.check(keys, [m.model], "R3")
            m.power_loss()
            m.open()
            m.check(keys, [m.model], "R1")

    v.run("1500 changes", [guarded(long_life, s) for s in range(max(1, n(6)))])

    def full_log(m, rng):
        """Power loss at a random step deep into a long life, where files are rewritten."""
        keys = [f"k{i}" for i in range(20)]
        m.open()
        for _ in range(3):
            for _ in range(rng.randint(20, 160)):
                m.change(a_change(rng, keys))
            for _ in range(60):
                pending = m.change(a_change(rng, keys), rng.randint(3, 9))
                if pending is not None:
                    break
            m.power_loss()
            m.open()
            m.model = m.check(keys, [m.model] + ([pending] if pending is not None else []), "R1")

    v.run("power loss late in life", (guarded(full_log, 30_000 + s) for s in range(n(300))))
    return v.result()
