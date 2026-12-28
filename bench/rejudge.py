"""Judges finished runs again with more episodes: python3 -m bench.rejudge 6 [run ...]"""

import json
import shutil
import sys

from .history import build
from .paths import RESULTS, ROOMS, RUNS, dump
from .run import verdict


def main():
    scale, names = float(sys.argv[1]), sys.argv[2:] or sorted(p.name for p in RESULTS.iterdir())
    for name in names:
        out, run = RESULTS / name, RUNS / name
        if (out / "strict.json").exists():
            continue
        info = json.loads((out / "run.json").read_text())
        for room in ROOMS:
            (run / room).mkdir(exist_ok=True)
        judged = verdict(run, info["task"], build(run, out / "work", info["arm"]), scale)
        if judged is None:
            print(name, "didn't build", flush=True)
            continue
        dump(out / "strict.json", judged | {"scale": scale})
        print(name, judged["episodes"], {r: d["why"] for r, d in judged["rules"].items() if not d["ok"]} or "holds", flush=True)
        for junk in ("history", *ROOMS):
            shutil.rmtree(run / junk, ignore_errors=True)


if __name__ == "__main__":
    main()
