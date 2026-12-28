"""Prepares transcripts for publication: what the agent did stays, what its start message says about the operator's machine goes."""

import gzip
import json
import re
from pathlib import Path

from .paths import REPO, scrub

START = {"type", "subtype", "event", "cwd", "tools", "mcp_servers", "model", "permissionMode", "claude_code_version", "sandbox_enabled"}


def folders():
    """Names in the operator's home, which a careless `ls` prints."""
    home, names = Path.home(), set()
    for place in ("", ".cache", ".config", ".local/share"):
        if (home / place).is_dir():
            names |= {p.name for p in (home / place).iterdir()}
    return "|".join(sorted(map(re.escape, names), key=len, reverse=True))


def clean(text, listing):
    kept = []
    for line in scrub(text).splitlines():
        if '"type":"rate_limit_event"' in line or '"type": "rate_limit_event"' in line:
            continue
        event = json.loads(line) if line.startswith("{") and ('"init"' in line[:200]) else {}
        if event.get("subtype") == "init":
            line = json.dumps({k: v for k, v in event.items() if k in START})
        elif event.get("event") == "init":
            line = json.dumps({"event": "init", "init": {k: v for k, v in event["init"].items() if k in START}})
        line = re.sub(rf"/home/(?:{Path.home().name[0]}\w{{0,3}})(?=\")", "/home/user", line)
        kept.append(listing.sub("[other folders]", line))
    return "\n".join(kept) + "\n"


def main():
    listing = re.compile(rf"(?:(?:{folders()})(?:\\n|\n)){{5,}}(?:{folders()})?")
    for path in sorted((REPO / "results").glob("*/*/transcript.jsonl.gz")):
        before = gzip.decompress(path.read_bytes()).decode()
        after = clean(before, listing)
        if after != before:
            path.write_bytes(gzip.compress(after.encode(), mtime=0))
            print("cleaned", path.parent.name)


if __name__ == "__main__":
    main()
