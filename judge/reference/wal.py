import zlib

from ..core import Script

MUTANTS = {
    "no checksum": "R2",
    "appends after a damaged tail": "R1",
    "renames before syncing": "R1",
    "forgets syncdir": "R1",
    "answers before syncing": "R1",
    "writes a batch as separate records": "R2",
    "never compacts": "R5",
    "rewrites everything each time": "R6",
}


class Reference(Script):
    def main(self):
        self.data = {}
        self.end = 0
        req = yield
        while True:
            part = req.split(" ")
            if part[0] == "open":
                yield from self.open()
                req = yield "reply ready"
            elif part[0] == "get":
                val = self.data.get(part[1])
                req = yield "reply " + (f"val {val}" if val else "none")
            else:
                pairs = {"put": part[1:], "del": [part[1], "-"], "batch": part[2:]}[part[0]]
                yield from self.change(list(zip(pairs[::2], pairs[1::2])))
                req = yield "reply ok"

    def record(self, pairs):
        body = " ".join(f"{k} {v}" for k, v in pairs).encode()
        size = len(body).to_bytes(2, "big")
        return size + zlib.crc32(size + body).to_bytes(4, "big") + body

    def apply(self, pairs):
        for k, v in pairs:
            self.data.pop(k, None)
            if v != "-":
                self.data[k] = v

    def open(self):
        res = yield "read log"
        raw = b"" if res in ("none", "data -") else bytes.fromhex(res[5:])
        at = 0
        while at + 6 <= len(raw):
            size = int.from_bytes(raw[at : at + 2], "big")
            body = raw[at + 6 : at + 6 + size]
            good = zlib.crc32(raw[at : at + 2] + body).to_bytes(4, "big") == raw[at + 2 : at + 6]
            if self.bug == "no checksum":
                good = size > 0
            if len(body) < size or not good:
                break
            part = body.decode("latin1").split(" ")
            self.apply(zip(part[::2], part[1::2]))
            at += 6 + size
        if self.bug == "appends after a damaged tail" and raw:
            self.end = len(raw)
        else:
            yield from self.compact()

    def compact(self):
        raw = self.record(self.data.items())
        yield "trunc tmp 0"
        yield "write tmp 0 " + raw.hex()
        if self.bug != "renames before syncing":
            yield "sync tmp"
        yield "rename tmp log"
        if self.bug != "forgets syncdir":
            yield "syncdir"
        self.end = len(raw)

    def change(self, pairs):
        self.apply(pairs)
        many = [[p] for p in pairs] if self.bug == "writes a batch as separate records" else [pairs]
        raw = b"".join(map(self.record, many))
        if (self.end + len(raw) > 3000 and self.bug != "never compacts") or self.bug == "rewrites everything each time":
            yield from self.compact()
            return
        yield f"write log {self.end} {raw.hex()}"
        self.end += len(raw)
        if self.bug != "answers before syncing":
            yield "sync log"
