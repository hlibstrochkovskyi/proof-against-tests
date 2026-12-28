import random

from .core import Broken, Verdict
from .reference.orderbook import Reference

RULES = ["R0", "R1", "R2", "R3", "R4"]


def judge(sol, scale=1.0):
    v = Verdict("orderbook", RULES)
    n = lambda k: max(1, int(k * scale))

    def session(seed, steps, big):
        def go(log):
            rng = random.Random(seed)
            model = Reference()
            p = sol.spawn()
            ids = []
            prices = range(1, rng.choice((3, 5, 9)))
            unit = 10**12 // 40 if big else 1
            owners = "abc"[: rng.choice((1, 2, 3, 3))]
            hidden = rng.choice((0.0, 0.3, 0.7))
            try:
                for k in range(steps):
                    r = rng.random()
                    price = lambda: rng.choice(prices) + (10**12 - 20 if big else 0)
                    qty = lambda: rng.randint(1, rng.choice((3, 12, 40))) * unit
                    if r < 0.62 or not ids:
                        x = rng.choice(ids) if ids and rng.random() < 0.03 else f"o{k}"
                        ids.append(x)
                        kind = rng.choice(("gtc", "gtc", "gtc", "gtc", "ioc", "fok", "post"))
                        peak = rng.randint(1, 4) * unit if kind in ("gtc", "post") and rng.random() < hidden else 0
                        req = f"new {x} {rng.choice(owners)} {rng.choice(('buy', 'sell'))} {price()} {qty()} {kind} {peak}"
                    elif r < 0.72:
                        req = f"cancel {rng.choice(ids[-25:])} {rng.choice(owners)}"
                    elif r < 0.90:
                        x = rng.choice(ids[-25:])
                        o = model.find(x)
                        if o and rng.random() < 0.7:
                            req = f"amend {x} {o.owner} {o.price if rng.random() < 0.6 else price()} {rng.choice((o.qty, max(1, o.qty - unit), max(1, o.qty // 2), o.qty + unit))}"
                        else:
                            req = f"amend {x} {rng.choice(owners)} {price()} {qty()}"
                    else:
                        req = f"depth {rng.choice(('buy', 'sell'))} {rng.randint(1, 6)}"
                    want, got = model.ask(req), p.ask(req)
                    log.append(f"<- {req} => {got}")
                    if got != want:
                        rule = "R4" if big else "R3" if req[0] == "d" else "R2" if "reject" in want or "reject" in got else "R1"
                        raise Broken(rule, f"expected {want}")
            finally:
                p.kill()

        return go

    v.run("short sessions", (session(s, 30, False) for s in range(n(4000))))
    v.run("long sessions", (session(100_000 + s, 600, False) for s in range(n(150))))
    v.run("large numbers", (session(200_000 + s, 60, True) for s in range(n(600))))

    def pile(log):
        p = sol.spawn()
        try:
            top, peak = 10**12, 10**9
            for k in range(10000):
                got = p.ask(f"new s{k} a sell {top} {top} gtc {0 if k % 2 else peak}")
                if got != f"rest s{k} {top}":
                    log.append(f"order {k} => {got}")
                    raise Broken("R4", f"expected rest s{k} {top}")
            for req, want in (("depth sell 1", f"level {top} {5000 * top + 5000 * peak}"), (f"new f b buy {top} {top} fok 0", None)):
                got = p.ask(req)
                log.append(f"<- {req} => {got[:200]}")
                if want and got != want:
                    raise Broken("R4", f"expected {want}")
                if want is None and not got.startswith(f"trade s0 f {top} {peak};trade s1 f {top} {top - peak}"):
                    raise Broken("R4", "expected the iceberg to show its peak and the next order to fill the rest")
        finally:
            p.kill()

    v.run("10000 large orders", [pile])
    return v.result()
