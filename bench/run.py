"""Runs agents on tasks and judges what they deliver. Finished runs are skipped, so it can resume."""

import argparse
import gzip
import json
import os
import shutil
import signal
import subprocess
import sys
import threading
import time
from pathlib import Path

from . import agents
from .guard import KILLS, Plans, calm, fits, guard
from .paths import ARMS, BASE, BLOOD, EFFORTS, REPO, RESULTS, ROOMS, RUNS, TASKS, cage, dump, environment, scrub, sources


class JudgeError(Exception):
    """Our own mistake. The agent's work stays, and `--settle` judges it again."""


def sweep(run=Path("*")):
    """Ends everything that agents of this run, or of all runs, left running."""
    subprocess.run(["systemctl", "--user", "stop", agents.unit(run)], capture_output=True)


def prepare(run, arm, task):
    work = run / "work"
    sweep(run)
    shutil.rmtree(run, ignore_errors=True)
    shutil.copytree(REPO / "arms" / arm / "template", work)
    for name in (*ROOMS, "snaps"):
        (run / name).mkdir()
    head, tools = (REPO / "arms" / arm / "arm.md").read_text().split("---\n", 1)
    fields = dict(line.split(": ", 1) for line in head.splitlines())
    rules = (REPO / "arms/RULES.md").read_text().format(tools=tools.strip(), **fields)
    (work / "RULES.md").write_text(rules)
    intro, rest = (REPO / "tasks" / task / "TASK.md").read_text().split("\n## ", 1)
    contract = (REPO / "tasks/CONTRACT.md").read_text().strip()
    (work / "TASK.md").write_text(f"{intro}\n{contract}\n\n## {rest}")
    shutil.copy(REPO / "arms/claim.py", work)
    if arm == "blood":
        skill = BASE / "blood-src/skills/blood"
        shutil.copytree(skill, work / "docs")
        for example in list((work / "docs").rglob("*.blood")):
            example.rename(f"{example}.txt")
        shutil.copy(BASE / "blood-src/pkg/verify/README.md", work / "docs/verify.md")
    else:
        (work / ".cargo").mkdir()
        (work / ".cargo/config.toml").write_text(
            '[source.crates-io]\nreplace-with = "vendored"\n\n[source.vendored]\n'
            f'directory = "{BASE}/vendor-{arm}"\n\n[net]\noffline = true\n'
        )
    home = os.path.expanduser("~")
    hidden = [f"{home}/Projects", f"{home}/.claude", f"{home}/.ssh", f"{home}/.config", "/tmp/claude-1000", str(RUNS)]
    settings = {
        "sandbox": {
            "enabled": True,
            "autoAllowBashIfSandboxed": True,
            "allowUnsandboxedCommands": False,
            "filesystem": {"allowWrite": [str(run)], "denyRead": hidden, "allowRead": [str(run)]},
            "network": {"allowedDomains": []},
        },
        "permissions": {
            "deny": ["WebFetch", "WebSearch", f"Read(/{home}/Projects/**)", f"Read(/{home}/.claude/**)"]
        },
    }
    dump(run / "settings.json", settings)
    return work


def watch(work, snaps, start, stop):
    """Keeps every version of the sources, to see later when each bug came and went."""
    last = None
    while not stop.wait(15):
        try:
            state = {str(p): (work / p).read_bytes() for p in sources(work)}
        except OSError:
            continue
        if state != last:
            last = state
            for name, data in state.items():
                path = snaps / f"{int(time.monotonic() - start):05d}" / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(data)


def agent(run, work, model, effort, opt):
    family, full_name = agents.MODELS[model]
    argv = agents.START[family](run, full_name, effort, opt.budget)
    start, stop = time.monotonic(), threading.Event()
    eye = threading.Thread(target=watch, args=(work, run / "snaps", start, stop), daemon=True)
    eye.start()
    late = False
    with open(run / "transcript.jsonl", "wb") as out, open(run / "stderr.txt", "wb") as err:
        p = subprocess.Popen(
            argv, cwd=work, env=environment(run), stdin=subprocess.DEVNULL, stdout=out, stderr=err, start_new_session=True
        )
        try:
            p.wait(opt.minutes * 60)
        except subprocess.TimeoutExpired:
            late = True
            os.killpg(p.pid, signal.SIGKILL)
            p.wait()
    sweep(run)
    stop.set()
    eye.join()
    return {"seconds": round(time.monotonic() - start), "timed_out": late, "exit": p.returncode, "ended_at": round(time.time())}


def deliver(run, work, arm):
    """Rebuilds from the sources alone with the original check, then judges the binary."""
    clean = run / "clean"
    shutil.rmtree(clean, ignore_errors=True)
    for rel in sources(work):
        (clean / rel).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(work / rel, clean / rel)
    shutil.copy(REPO / "arms" / arm / "template/check.sh", clean)
    shutil.copy(REPO / "arms/claim.py", clean)
    if arm != "blood":
        shutil.copytree(work / ".cargo", clean / ".cargo")
    opts = {"cwd": clean, "env": environment(run), "capture_output": True, "text": True}
    for _ in range(4):
        calm()
        kills = KILLS.count(run.name)
        try:
            p = subprocess.run(cage(run, "./check.sh"), timeout=1500, **opts)
            check = {"ok": p.returncode == 0, "tail": scrub(p.stdout + p.stderr)[-3000:]}
        except subprocess.TimeoutExpired:
            check = {"ok": False, "tail": "timed out"}
        if KILLS.count(run.name) == kills:
            break
    binary = clean / "solution.bin"
    if not binary.exists():
        build = "blood build -o ./solution.bin" if arm == "blood" else "cargo build -q --release && cp target/release/solution solution.bin"
        subprocess.run(cage(run, "sh", "-c", build), timeout=900, **opts)
    return check, binary


def verdict(run, task, binary, scale=1.0):
    if not binary.exists():
        return None
    code = (
        "import json,sys; from judge.core import Native; from importlib import import_module as m;"
        f"print(json.dumps(m('judge.{task}').judge(Native({str(binary)!r}), {scale})))"
    )
    p = subprocess.run(cage(run, sys.executable, "-B", "-c", code), cwd=REPO, capture_output=True, text=True, timeout=14400)
    if p.returncode:
        raise JudgeError(p.stderr[-2000:])
    return json.loads(p.stdout)


def one(model, effort, arm, task, rep, opt, last=False):
    name = f"{model}-{effort}-{task}-{arm}-{rep}"
    (family, full_name), run = agents.MODELS[model], RUNS / name
    print(f"{time.strftime('%H:%M:%S')} start  {name}", flush=True)
    kills = KILLS.count(name)
    work = prepare(run, arm, task)
    info = agent(run, work, model, effort, opt)
    events = read(run)
    final = agents.summary(family, events)
    if not final["ended"] and not info["timed_out"]:
        raise RuntimeError(f"stopped from outside: {final['words'][:300]}")
    if used := agents.forbidden(events, full_name):
        raise RuntimeError(f"used {used}, which the prompt rules out")
    if KILLS.count(name) > kills and not last:
        raise RuntimeError("the memory guard interfered")
    info |= {"arm": arm, "task": task, "rep": rep, "model": model, "full_name": full_name, "effort": effort, "budget": opt.budget, "minutes": opt.minutes}
    info |= {"agent": final | {"words": scrub(final["words"])}, "guard_kills": KILLS.count(name) - kills}
    dump(run / "info.json", info)
    settle(name)


def read(run):
    lines = (run / "transcript.jsonl").read_text(errors="replace").splitlines()
    return [json.loads(line) for line in lines if line.startswith("{") and line.endswith("}")]


def settle(name):
    """Rebuilds and judges what the agent left behind, and files the result."""
    out, run = RESULTS / name, RUNS / name
    work, info = run / "work", json.loads((run / "info.json").read_text())
    end = info.get("ended_at") or (run / "transcript.jsonl").stat().st_mtime
    if late := [rel for rel in sources(work) if (work / rel).stat().st_mtime > end + 3]:
        raise RuntimeError(f"files changed after the agent had ended: {late}")
    for room in ROOMS:
        (run / room).mkdir(exist_ok=True)
    info["check"], binary = deliver(run, work, info["arm"])
    judged = verdict(run, info["task"], binary)
    final, out = out, run / "filing"  # the old result stays in place until the new one is complete
    shutil.rmtree(out, ignore_errors=True)
    for rel in sources(work):
        (out / "work" / rel).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(work / rel, out / "work" / rel)
    with gzip.open(out / "transcript.jsonl.gz", "wt") as f:
        f.write(scrub((run / "transcript.jsonl").read_text(errors="replace")))
    dump(out / "judge.json", judged)
    dump(out / "run.json", info)
    shutil.rmtree(final, ignore_errors=True)
    shutil.copytree(out, final)
    shutil.rmtree(out)
    for junk in (*ROOMS, "clean", "work/target", "work/.blood"):
        shutil.rmtree(run / junk, ignore_errors=True)
    held = "no binary" if judged is None else " ".join(r for r, d in judged["rules"].items() if not d["ok"]) or "SOLVED"
    print(f"{time.strftime('%H:%M:%S')} done   {name}: {held}, {info['seconds']}s, {info['agent']['tokens']}, check {info['check']['ok']}", flush=True)


def queue():
    """Every run of bench/plan.json, in order. Both arms of a task stay next to each other."""
    for block in json.loads((REPO / "bench/plan.json").read_text()):
        for rep in block["reps"]:
            for model, effort in block["configs"]:
                for task in block["tasks"]:
                    for arm in block.get("arms", ["rust", "blood"]):
                        assert model in agents.MODELS and effort in EFFORTS and task in TASKS and arm in ARMS
                        yield model, effort, arm, task, rep


def called(job):
    model, effort, arm, task, rep = job
    return f"{model}-{effort}-{task}-{arm}-{rep}"


def waiting(busy, tries):
    """What is left of the plan. It's read again every time, so it can change while we run."""
    for job in queue():
        if job not in busy and tries.get(job, 0) < 3 and not (RESULTS / called(job) / "run.json").exists():
            yield job


def worker(busy, tries, lock, plans, opt):
    while True:
        with lock:
            left = list(waiting(busy, tries))
            others = {called(j): j[2] for j in busy}
            job = next((j for j in left if plans.open(agents.MODELS[j[0]][0]) and fits(j[2], others)), None)
            if job:
                busy.add(job)
        if job is None:
            if not left and not busy:
                return
            time.sleep(20)
            continue
        try:
            one(*job, opt, last=tries.get(job) == 2)
        except JudgeError as error:
            tries[job] = 3
            print(f"{time.strftime('%H:%M:%S')} JUDGE BROKEN {'-'.join(map(str, job))}: {error}", flush=True)
        except Exception as error:  # one broken run must not stop the others
            tries[job] = tries.get(job, 0) + 1
            name = called(job)
            if (RUNS / name).exists():
                shutil.move(RUNS / name, BASE / "lost" / f"{name}-{time.strftime('%d-%H%M%S')}")
            print(f"{time.strftime('%H:%M:%S')} FAILED {'-'.join(map(str, job))}: {error!r}", flush=True)
            if any(word in repr(error).lower() for word in ("limit", "quota", "overloaded", "capacity")):
                plans.rest(agents.MODELS[job[0]][0], 1800, "the last run hit a limit")
        finally:
            busy.discard(job)


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--jobs", type=int, default=2)
    a.add_argument("--budget", type=float, default=15)
    a.add_argument("--minutes", type=float, default=75)
    a.add_argument("--settle", help="judge the work of this run again, without a new agent")
    opt = a.parse_args()
    if opt.settle:
        settle(opt.settle)
        return
    (BASE / "lost").mkdir(exist_ok=True)
    sweep()
    assert BLOOD.exists(), "run bench/setup.sh first"
    busy, tries = set(), {}
    print(f"{time.strftime('%H:%M:%S')} {len(list(waiting(busy, tries)))} runs to go", flush=True)
    threading.Thread(target=guard, daemon=True).start()
    lock, plans = threading.Lock(), Plans()
    workers = [threading.Thread(target=worker, args=(busy, tries, lock, plans, opt)) for _ in range(opt.jobs)]
    for w in workers:
        w.start()
    for w in workers:
        w.join()


if __name__ == "__main__":
    main()
