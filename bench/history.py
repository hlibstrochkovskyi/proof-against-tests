"""Rebuilds the snapshots of a run and judges each one, to see when every bug came and went."""

import hashlib
import json
import re
import shutil
import subprocess
import sys

from .paths import REPO, RESULTS, ROOMS, RUNS, cage, dump, environment
from .run import verdict

LIMIT = 24
SCALE = 0.15


def program(snap, arm):
    """The files that end up in the binary. A model or a test changes nothing here."""
    if arm == "blood":
        picked = [p for p in snap.rglob("*.blood") if not re.search(r"(_tests?|_spec|model\w*|world\w*)\.blood$", p.name)]
    else:
        picked = [*snap.glob("src/**/*.rs"), snap / "Cargo.toml"]
    return hashlib.sha256(b"".join(p.name.encode() + p.read_bytes() for p in sorted(picked))).hexdigest()


def thin(versions):
    if len(versions) <= LIMIT:
        return versions
    step = (len(versions) - 1) / (LIMIT - 1)
    return [versions[round(k * step)] for k in range(LIMIT)]


def build(run, snap, arm):
    room = run / "history"
    keep = room / "target"
    for old in room.glob("*") if room.exists() else ():
        if old != keep:
            shutil.rmtree(old) if old.is_dir() else old.unlink()
    shutil.copytree(snap, room, dirs_exist_ok=True, copy_function=shutil.copyfile)
    if arm != "blood":
        shutil.copytree(run / "work/.cargo", room / ".cargo")
    command = "blood build -o ./solution.bin" if arm == "blood" else "cargo build -q --release && cp target/release/solution solution.bin"
    try:
        subprocess.run(cage(run, "sh", "-c", command), cwd=room, env=environment(run), capture_output=True, timeout=600)
    except subprocess.TimeoutExpired:
        pass
    return room / "solution.bin"


def history(name):
    out, run = RESULTS / name, RUNS / name
    if (out / "history.json").exists() or not (run / "snaps").exists():
        return
    info = json.loads((out / "run.json").read_text())
    versions, last = [], program(REPO / "arms" / info["arm"] / "template", info["arm"])
    for snap in sorted((run / "snaps").iterdir()):
        code = program(snap, info["arm"])
        if code != last:
            last = code
            versions.append(snap)
    for room in ROOMS:
        (run / room).mkdir(exist_ok=True)
    points = []
    for snap in thin(versions):
        judged = verdict(run, info["task"], build(run, snap, info["arm"]), SCALE)
        broken = None if judged is None else [r for r, d in judged["rules"].items() if not d["ok"]]
        points.append({"second": int(snap.name), "broken": broken})
        print(name, points[-1], flush=True)
    dump(out / "history.json", {"versions": len(versions), "points": points})
    for junk in ("history", *ROOMS):
        shutil.rmtree(run / junk, ignore_errors=True)


if __name__ == "__main__":
    for each in sys.argv[1:] or sorted(p.name for p in RESULTS.iterdir()):
        history(each)
