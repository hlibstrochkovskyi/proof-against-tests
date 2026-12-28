"""Keeps the machine and the plans usable: our work gives way long before anybody else notices."""

import json
import os
import select
import signal
import subprocess
import threading
import time
from datetime import datetime
from pathlib import Path

from .paths import BASE, RUNS, SLICE, memory

SPARED = {"claude", "agy", "codex", "bwrap", "systemd-run", "python3", "sh", "bash", "socat"}
FULL = {"five_hour": 0.75, "seven_day": 0.88}
MORE = {"claude": {"five_hour": 0.9}}  # what the operator gave free. The rest is for the runs that are on their way
KILLS = []
NEEDS = {"rust": 1200, "blood": 2650}  # megabytes: tests stay small most of the time, a model checker fills its cage


def ours():
    """Processes that work inside a run directory, largest first."""
    found = []
    for proc in Path("/proc").iterdir():
        try:
            if proc.name.isdigit() and str(RUNS) in (where := os.readlink(proc / "cwd")) and (proc / "comm").read_text().strip() not in SPARED:
                found.append((int((proc / "statm").read_text().split()[1]), int(proc.name), Path(where).relative_to(RUNS).parts[0]))
        except (OSError, ValueError, IndexError):
            continue
    return sorted(found, reverse=True)


def guard():
    """Kills our largest process when memory gets tight."""
    while True:
        time.sleep(0.5)
        available, swap = memory()
        if available < 1500 or (available < 2200 and swap < 1500):
            for pages, pid, run in ours()[:1]:
                print(f"guard: memory is tight, killing {pid} of {run} ({pages // 256} MB)", flush=True)
                KILLS.append(run)
                try:
                    os.kill(pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
            time.sleep(1)


def calm(free=3500):
    """Waits until a new process fits without taking memory from anybody else."""
    while memory()[0] < free:
        time.sleep(15)


def using(name):
    """Megabytes that the programs of a run hold right now."""
    try:
        stat = dict(line.split() for line in (SLICE / f"verify-bench-{name}.scope/memory.stat").read_text().splitlines())
        return (int(stat["anon"]) + int(stat["shmem"])) >> 20
    except OSError:
        return 0


def fits(arm, others):
    """Whether a run has room beside the others even after they have all grown. `others` maps their names to their arms."""
    need = lambda a: NEEDS.get(a, NEEDS["blood"])
    growth = sum(max(0, need(a) - using(name)) for name, a in others.items())
    return memory()[0] - growth - need(arm) > 1600


def claude_windows():
    """Claude Code reports the plan only along with an answer, so this asks the cheapest model for one word."""
    argv = ["claude", "-p", "--model", "haiku", "--effort", "low", "--safe-mode", "--tools", "", "--no-session-persistence", "--output-format", "stream-json", "--verbose", "Say ok."]
    text = subprocess.run(argv, capture_output=True, text=True, timeout=90, stdin=subprocess.DEVNULL, cwd=BASE).stdout
    events = [json.loads(line) for line in text.splitlines() if line.startswith("{")]
    told = [e["rate_limit_info"] for e in events if e.get("type") == "rate_limit_event"]
    return [(name, w["utilization"], w["resetsAt"]) for name, w in told[-1]["unifiedWindows"].items()]


def gemini_windows():
    text = subprocess.run(["agy", "usage"], capture_output=True, text=True, timeout=90, stdin=subprocess.DEVNULL).stdout
    rows = [line.split("\t") for line in text.splitlines()]
    names = {"Weekly Limit Remaining": "seven_day", "Five Hour Limit Remaining": "five_hour"}
    return [
        (names[r[1]], 1 - int(r[2].rstrip("%")) / 100, datetime.fromisoformat(r[3]).timestamp())
        for r in rows
        if len(r) == 4 and r[0].startswith("Gemini") and r[1] in names and r[3]
    ]


def codex_windows():
    p = subprocess.Popen(["codex", "app-server"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
    say = lambda message: (p.stdin.write(json.dumps(message) + "\n"), p.stdin.flush())
    try:
        say({"id": 0, "method": "initialize", "params": {"clientInfo": {"name": "bench", "title": "bench", "version": "1"}}})
        end = time.monotonic() + 30
        while time.monotonic() < end:
            if not select.select([p.stdout], [], [], 1)[0]:
                continue
            line = p.stdout.readline()
            if not line:
                break
            answer = json.loads(line)
            if answer.get("id") == 0:
                say({"method": "initialized"})
                say({"id": 1, "method": "account/rateLimits/read"})
            elif answer.get("id") == 1:
                limits = answer["result"]["rateLimits"]
                pairs = (("five_hour", limits["primary"]), ("seven_day", limits["secondary"]))
                return [(name, w["usedPercent"] / 100, w["resetsAt"]) for name, w in pairs if w]
        return []
    finally:
        p.kill()
        p.wait()


WINDOWS = {"claude": claude_windows, "gemini": gemini_windows, "codex": codex_windows}


class Plans:
    """Says how long each provider has to rest. The operator needs the rest of every plan."""

    def __init__(self):
        self.until = {}
        self.checked = {}
        self.lock = threading.Lock()

    def rest(self, family, seconds, why):
        print(f"{time.strftime('%H:%M:%S')} {family} rests for {seconds / 60:.0f} min: {why}", flush=True)
        self.until[family] = time.time() + seconds

    def open(self, family):
        with self.lock:
            if time.time() < self.until.get(family, 0):
                return False
            if time.time() - self.checked.get(family, 0) < 120:
                return True
            self.checked[family] = time.time()
            try:
                windows = WINDOWS[family]()
            except (OSError, ValueError, LookupError, subprocess.SubprocessError) as error:
                self.rest(family, 600, f"can't read the plan ({error!r})")
                return False
            full = [(reset - time.time() + 60, f"{used:.0%} of {name}") for name, used, reset in windows if used >= (FULL | MORE.get(family, {})).get(name, 1) and reset > time.time()]
            if full:
                self.rest(family, *max(full))
            return not full
