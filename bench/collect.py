"""Turns finished runs into one table: results/summary.json."""

import gzip
import json
import re

from .agents import outputs, price
from .clean import main as clean
from .paths import ARMS, EFFORTS, REPO, RESULTS, TASKS, dump

TEST_FILE = re.compile(r"(_tests?|_spec|model\w*|world\w*)\.(blood|rs)$|^tests/")
PROOF = re.compile(r"\bproved:? \(?([\d,_]+) states", re.I)
TEMPLATE = {"app.blood", "package.blood", "src/main.rs"}


def lines(work):
    count = {"program": 0, "tests": 0}
    for path in work.rglob("*"):
        rel = str(path.relative_to(work))
        if path.suffix not in (".rs", ".blood") or rel in TEMPLATE or "example" in rel:
            continue
        text = path.read_text()
        kind = "tests" if TEST_FILE.search(rel) else "program"
        inline = re.search(r"^#\[cfg\(test\)\]\s*\nmod \w+ \{", text, re.M)
        if kind == "program" and inline:
            count["tests"] += sum(1 for x in text[inline.start():].splitlines() if x.strip())
            text = text[: inline.start()]
        count[kind] += sum(1 for x in text.splitlines() if x.strip())
    return count


def row(folder):
    info = json.loads((folder / "run.json").read_text())
    judged = json.loads((folder / "judge.json").read_text())
    again = folder / "strict.json"
    trials = [t for t in (judged, json.loads(again.read_text()) if again.exists() else None) if t]
    rules = {}  # the first check that broke a rule decides, and the longer second one can still break it
    for trial in trials:
        for r, d in trial["rules"].items():
            if r not in rules or rules[r]["ok"]:
                rules[r] = d | {"of": trial["episodes"]}
    try:
        claim = json.loads((folder / "work/CLAIM.json").read_text())
    except (OSError, ValueError):
        claim = {"rules": {}, "bugs": []}
    claims = {r: c.get("status") for r, c in claim["rules"].items()}
    broken = [r for r, d in rules.items() if not d["ok"]]
    with gzip.open(folder / "transcript.jsonl.gz", "rt") as f:
        printed = list(outputs(json.loads(line) for line in f if line.startswith("{")))
    states = [int(re.sub("[,_]", "", n)) for text in printed for n in PROOF.findall(text)]
    agent = info["agent"]
    history = folder / "history.json"
    return {
        "name": folder.name,
        "model": info["model"],
        "effort": info["effort"],
        "arm": info["arm"],
        "task": info["task"],
        "rep": info["rep"],
        "solved": bool(trials) and all(t["solved"] for t in trials),
        "built": judged is not None,
        "rules": {r: d["ok"] for r, d in rules.items()},
        "broken": {r: {k: rules[r][k] for k in ("count", "of", "why", "trace")} for r in broken},
        "episodes": sum(t["episodes"] for t in trials),
        "claims": claims,
        "false_claims": [r for r in broken if claims.get(r) in ("proved", "tested")],
        "bugs": [b for b in claim["bugs"] if not b["what"].lower().startswith("planted")],
        "check": info["check"]["ok"],
        "timed_out": info["timed_out"],
        "ended": agent["ended"],
        "minutes": round(info["seconds"] / 60, 1),
        "cost": price(info["model"], agent),
        "turns": agent["turns"],
        "tokens": agent["tokens"],
        "guard_kills": info["guard_kills"],
        "lines": lines(folder / "work"),
        "states": max(states, default=0),
        "history": json.loads(history.read_text()) if history.exists() else None,
    }


def main():
    clean()
    folders = [p for p in RESULTS.iterdir() if (p / "run.json").exists()] if RESULTS.exists() else []
    rows = [row(p) for p in folders]
    rows.sort(key=lambda r: (r["model"], EFFORTS.index(r["effort"]), TASKS.index(r["task"]), ARMS.index(r["arm"]), r["rep"]))
    dump(REPO / "results/summary.json", rows)
    for r in rows:
        held = f"{sum(r['rules'].values())}/{len(r['rules'])}"
        found = ",".join(f"{b['rule']}:{b['found_by']}" for b in r["bugs"])
        print(
            f"{r['name']:34} {'SOLVED' if r['solved'] else 'failed'} {held:5} broken={','.join(r['broken']) or '-':12}"
            f" false={','.join(r['false_claims']) or '-':9} {r['minutes']:5}min {(r['tokens'] or {}).get('output', 0) // 1000:4}k out ${r['cost'] or 0:.2f} {r['lines']} states={r['states']} bugs[{found}]"
        )


if __name__ == "__main__":
    main()
