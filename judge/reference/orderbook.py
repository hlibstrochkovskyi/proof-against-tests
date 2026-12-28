MUTANTS = {
    "an iceberg keeps its place": "R1",
    "fill-or-kill counts own orders": "R1",
    "fill-or-kill ignores hidden quantity": "R1",
    "a smaller amend loses its place": "R1",
    "post ignores own orders": "R2",
    "a killed id can be used again": "R2",
    "depth shows hidden quantity": "R3",
    "wraps at 64 bits": "R4",
}


class Order:
    def __init__(self, oid, owner, side, price, qty, peak):
        self.id, self.owner, self.side, self.price, self.qty, self.peak = oid, owner, side, price, qty, peak
        self.shown = 0


class Reference:
    def __init__(self, bug=None):
        self.bug = bug
        self.book = {"buy": [], "sell": []}  # each in arrival order
        self.used = set()

    def kill(self):
        pass

    def find(self, oid):
        return next((o for side in self.book.values() for o in side if o.id == oid), None)

    def ask(self, line):
        verb, *arg = line.split(" ")
        self.out = []
        getattr(self, verb)(*arg)
        return ";".join(self.out) or "-"

    def crossing(self, o):
        other = self.book["sell" if o.side == "buy" else "buy"]
        sign = 1 if o.side == "buy" else -1
        return sorted((r for r in other if sign * r.price <= sign * o.price), key=lambda r: sign * r.price)

    def new(self, oid, owner, side, price, qty, kind, peak):
        if oid in self.used:
            self.out.append(f"reject {oid} duplicate")
            return
        self.used.add(oid)
        o = Order(oid, owner, side, int(price), int(qty), int(peak))
        hits = self.crossing(o)
        if kind == "post" and any(r.owner != owner or self.bug != "post ignores own orders" for r in hits):
            self.out.append(f"reject {oid} cross")
            return
        if kind == "fok":
            own = self.bug == "fill-or-kill counts own orders"
            size = lambda r: r.shown if self.bug == "fill-or-kill ignores hidden quantity" else r.qty
            if sum(size(r) for r in hits if own or r.owner != owner) < o.qty:
                self.out.append(f"killed {oid} {o.qty}")
                if self.bug == "a killed id can be used again":
                    self.used.discard(oid)
                return
        self.enter(o, kind)

    def enter(self, o, kind):
        while o.qty:
            hits = self.crossing(o)
            if not hits:
                break
            r = hits[0]
            other = self.book[r.side]
            if r.owner == o.owner:
                other.remove(r)
                self.out.append(f"cancelled {r.id} {r.qty}")
                continue
            q = min(o.qty, r.shown)
            self.out.append(f"trade {r.id} {o.id} {r.price} {q}")
            o.qty -= q
            r.qty -= q
            r.shown -= q
            if r.qty == 0:
                other.remove(r)
            elif r.shown == 0:
                self.show(r)
                if self.bug != "an iceberg keeps its place":
                    other.remove(r)
                    other.append(r)
        if o.qty and kind == "ioc":
            self.out.append(f"killed {o.id} {o.qty}")
        elif o.qty:
            self.show(o)
            self.book[o.side].append(o)
            self.out.append(f"rest {o.id} {o.qty}")

    def show(self, o):
        o.shown = min(o.peak, o.qty) if o.peak else o.qty

    def cancel(self, oid, owner):
        o = self.find(oid)
        if not o or o.owner != owner:
            self.out.append(f"reject {oid} unknown")
            return
        self.book[o.side].remove(o)
        self.out.append(f"cancelled {oid} {o.qty}")

    def amend(self, oid, owner, price, qty):
        o = self.find(oid)
        price, qty = int(price), int(qty)
        if not o or o.owner != owner:
            self.out.append(f"reject {oid} unknown")
        elif price == o.price and qty <= o.qty:
            o.qty = qty
            o.shown = min(o.shown, qty)
            self.out.append(f"rest {oid} {qty}")
            if self.bug == "a smaller amend loses its place":
                self.book[o.side].remove(o)
                self.book[o.side].append(o)
        else:
            self.book[o.side].remove(o)
            self.enter(Order(oid, owner, o.side, price, qty, o.peak), "gtc")

    def depth(self, side, n):
        levels = {}
        for o in self.book[side]:
            levels[o.price] = levels.get(o.price, 0) + (o.qty if self.bug == "depth shows hidden quantity" else o.shown)
        for price in sorted(levels, reverse=side == "buy")[: int(n)]:
            total = levels[price]
            if self.bug == "wraps at 64 bits":
                total %= 1 << 52
            self.out.append(f"level {price} {total}")
