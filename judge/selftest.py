"""Tests the judge: it must accept the reference and catch every planted bug."""

import importlib
import sys
import time

from .core import InProc

TASKS = ["transfer", "rwlock", "wal", "replog", "saga", "orderbook", "collector", "gate", "pqueue"]


def main(argv):
    names = argv or TASKS
    failed = False
    for name in names:
        judge = importlib.import_module(f"judge.{name}").judge
        ref = importlib.import_module(f"judge.reference.{name}")
        t = time.time()
        res = judge(InProc(ref.Reference))
        print(f"{name}: reference {'ok' if res['solved'] else 'REJECTED'} in {res['episodes']} episodes, {time.time() - t:.1f}s")
        if not res["solved"]:
            failed = True
            for r, d in res["rules"].items():
                if not d["ok"]:
                    print("   ", r, d["count"], d["why"], *d["trace"][-25:], sep="\n      ")
        for bug, rule in ref.MUTANTS.items():
            t = time.time()
            res = judge(InProc(ref.Reference, bug), 0.5)
            broken = {r: d["count"] for r, d in res["rules"].items() if not d["ok"]}
            ok = rule in broken
            failed |= not ok
            print(f"   {'caught' if ok else 'MISSED'}  {bug}  {broken}  {time.time() - t:.1f}s")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
