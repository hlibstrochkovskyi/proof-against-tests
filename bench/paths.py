import json
import os
import re
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
BASE = Path(os.environ.get("VERIFY_BENCH_HOME", Path.home() / ".cache/verify-bench"))
RUNS = BASE / "runs"
RESULTS = REPO / "results" / "runs"
BLOOD = BASE / "toolchain" / "blood-0.0.25"
TASKS = ["transfer", "rwlock", "wal", "replog", "saga", "orderbook", "gate", "pqueue", "collector"]
EFFORTS = ["low", "medium", "high", "xhigh", "max"]
ARMS = ["rust", "blood", "rust-model"]
ROOMS = ("xdg", "cargo", "tmp")
IGNORED = {"target", ".blood", "docs", ".cargo", ".git", "xdg", "cargo", "__pycache__", "solution.bin"}


def sources(work):
    """The files the agent wrote or could have changed, without build output and docs."""
    for root, dirs, files in os.walk(work):
        dirs[:] = sorted(d for d in dirs if d not in IGNORED)
        for name in sorted(files):
            path = Path(root) / name
            if name not in IGNORED and path.stat().st_size < 1_000_000:
                yield path.relative_to(work)


def scrub(text):
    """Removes the operator's user name, mail address and host details."""
    text = re.sub(r"[\w.+-]+@[\w-]+\.[\w.-]+", "user@example.com", text)
    name = Path.home().name
    text = text.replace(str(Path.home()), "/home/user").replace(name, "user")
    # Streamed answers can cut the name in two: one piece ends with its start, the next ones hold the rest.
    for cut in range(len(name) - 1, 3, -1):
        text = text.replace(name[:cut] + '"', 'user"')
    for cut in range(1, len(name) - 3):
        text = text.replace('_delta":"' + name[cut:], '_delta":"')
    return re.sub(r'(?<=_delta":")([a-z]{5,})(?=")', lambda piece: "" if piece[1] in name else piece[1], text)


def dump(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data, indent=1, sort_keys=True) + "\n")


def environment(run):
    ours = ("CLAUDE", "ANTHROPIC", "T3", "BLOOD", "CARGO", "CODEX", "GEMINI", "AGY", "ANTIGRAVITY")
    return {k: v for k, v in os.environ.items() if not k.startswith(ours)} | {
        "PATH": f"{BLOOD}:{os.environ['PATH']}",
        "XDG_CACHE_HOME": str(run / "xdg"),
        "CARGO_HOME": str(run / "cargo"),
        "TMPDIR": "/tmp",  # every cage has its own. Socket paths must stay short, or Claude Code gives up its sandbox
        "CLAUDE_CODE_TMPDIR": "/tmp",
        "BLOOD_PKG_CACHE": str(BASE / "blood-pkgs"),
        "BLOOD_OFFLINE": "1",
    }


MEMORY = "2500M"
SLICE = Path(f"/sys/fs/cgroup/user.slice/user-{os.getuid()}.slice/user@{os.getuid()}.service/app.slice")
SCOPE = ["systemd-run", "--user", "--scope", "-q", "-p", f"MemoryMax={MEMORY}", "-p", "MemorySwapMax=0", "-p", "OOMPolicy=continue", "-p", "CPUWeight=20"]


def memory():
    """Megabytes of available memory and of free swap."""
    fields = dict(line.split(":") for line in open("/proc/meminfo"))
    return tuple(int(fields[k].split()[0]) // 1024 for k in ("MemAvailable", "SwapFree"))


def cage(run, *argv):
    """Runs a command that executes agent-written code: no network, read-only disk, bounded memory."""
    home = Path.home()
    hide = [x for d in (".ssh", ".claude", ".config") for x in ("--tmpfs", str(home / d))]
    return [
        *SCOPE, "bwrap", "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "--bind", str(run / "tmp"), "/tmp", *hide,
        "--bind", str(run), str(run), "--unshare-net", "--unshare-pid", "--die-with-parent", *map(str, argv),
    ]
