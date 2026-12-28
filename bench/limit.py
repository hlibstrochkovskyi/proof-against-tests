"""Keeps every cage within its memory. It kills the largest program inside a moment before the kernel would.

The effect on an agent is the same, but desktops raise an alarm for every kill by the kernel.
"""

import os
import signal
import time
from pathlib import Path

from .guard import SPARED
from .paths import MEMORY, SLICE

LIMIT = int(MEMORY.rstrip("M")) << 20
ROOM = 150 << 20
SPARE = 12 << 20


def rss(pid):
    try:
        if Path(f"/proc/{pid}/comm").read_text().strip() in SPARED:
            return 0
        return int(Path(f"/proc/{pid}/statm").read_text().split()[1]) * 4096
    except (OSError, IndexError):
        return 0


def check(cage):
    most = int((cage / "memory.max").read_text())
    if most == LIMIT:  # a new cage: leave the kernel some room above the limit, so that we come first
        (cage / "memory.max").write_text(str(LIMIT + ROOM))
        (cage / "memory.high").write_text(str(LIMIT))
    elif most != LIMIT + ROOM:
        return
    stat = dict(line.split() for line in (cage / "memory.stat").read_text().splitlines())
    if int(stat["anon"]) + int(stat["shmem"]) < LIMIT - SPARE:
        return
    pids = [int(p) for f in cage.rglob("cgroup.procs") for p in f.read_text().split()]
    size, pid = max(((rss(p), p) for p in pids), default=(0, 0))
    if size:
        os.kill(pid, signal.SIGKILL)
        print(f"{time.strftime('%H:%M:%S')} limit: {cage.name} is full, killed {pid} ({size >> 20} MB)", flush=True)
        time.sleep(0.2)


def limit():
    while True:
        for cage in SLICE.glob("*.scope"):
            try:
                check(cage)
            except (OSError, KeyError, ValueError):
                continue  # not a cage of ours, or it has just ended
        time.sleep(0.05)


if __name__ == "__main__":
    limit()
