"""Draws report/index.html, the pictures and the numbers in README.md from results/summary.json. Run after bench.collect."""

import json
import re
import sys
from base64 import b64encode
from collections import Counter
from html import escape
from pathlib import Path
from statistics import median

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
SOURCE = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "results/summary.json"
TARGET = Path(sys.argv[2]) if len(sys.argv) > 2 else HERE / "index.html"
RUNS = json.loads(SOURCE.read_text())
WORDS = {k: re.sub(r"(?<=\w)'", "’", v) for k, v in json.loads((HERE / "words.json").read_text()).items()}
PLAN = json.loads((ROOT / "bench/plan.json").read_text())

ARMS = {"rust": "Rust", "blood": "Blood"}
MODELS = {
    "haiku": "Haiku 5.5", "sonnet": "Sonnet 5.6", "opus": "Opus 5.6",
    "helium": "Gemini Helium", "neon": "Gemini 4 Neon", "astra": "GPT-6.3 Astra",
}
EFFORTS = ["low", "medium", "high"]
TASKS = {
    "collector": ("Garbage collector", "while the program keeps changing the heap"),
    "gate": ("Fair lock", "whose waiters may give up at any moment"),
    "pqueue": ("Lasting queue", "when the power fails between any two steps"),
    "transfer": ("Money transfers", "in a store that changes one key at a time"),
    "rwlock": ("Reader-writer lock", "for threads that stop at any instruction"),
    "wal": ("Crash-safe storage", "on a disk that tears writes"),
    "replog": ("Replicated log", "with leaders that die and come back"),
    "saga": ("Trip booking", "across three services that may not answer"),
    "orderbook": ("Matching engine", "where nothing races, as a control"),
}
HARD = ("collector", "gate", "pqueue")
WAYS = {"reading": "Reading the code", "random test": "Random tests", "model": "Model checker", "compiler or lint": "Compiler or linter", "unit test": "Unit tests"}
STEPS = 25  # of the shortest failure, shown for each broken rule
STANDS = 45  # seconds a version must stand to count, so half-made edits and planted bugs don't

planned = {(m, e, t) for block in PLAN for m, e in block["configs"] for t in block["tasks"]} | {(r["model"], r["effort"], r["task"]) for r in RUNS}


def pick(**want):
    return [r for r in RUNS if all(r[k] == v for k, v in want.items())]


def matched(**want):
    """The same model at the same level on the same task, once in each arm."""
    same = ("model", "effort", "task", "rep")
    return [(r, o) for r in pick(arm="rust", **want) for o in pick(arm="blood", **{k: r[k] for k in same})]


def mark(arm, held=True):
    shape = "dot" if arm == "rust" else "drop"
    return f'<svg class="mark {arm}{"" if held else " broke"}" aria-hidden="true"><use href="#{shape}"/><use href="#{shape}"/></svg>'


def run(r):
    """A mark that opens the run."""
    said = "every rule held" if r["solved"] else "broke " + ", ".join(r["broken"]) if r["built"] else "nothing that compiles"
    name = f"{MODELS[r['model']]} {r['effort']}, {TASKS[r['task']][0]} in {ARMS[r['arm']]}: {said}"
    return f'<button class="run" data-run="{RUNS.index(r)}" aria-label="{name}">{mark(r["arm"], r["solved"])}</button>'


def cell(**want):
    marks = "".join("".join(map(run, pick(arm=a, **want))) or '<span class="open"><span class="unseen">not run yet</span></span>' for a in ARMS)
    return f'<td><div class="cell">{marks}</div></td>'


def heap(pairs):
    return '<div class="heap" data-keys>' + "".join(f'<span class="pair">{run(r)}{run(o)}</span>' for r, o in pairs) + "</div>"


def lines(rows):
    """A list of names, each with marks and a count."""
    return '<dl class="lines">' + "".join(f"<div><dt>{name}</dt><dd>{marks}</dd><dd>{count}</dd></div>" for name, marks, count in rows) + "</dl>"


def tree(arm, tried, bug):
    """Every way a small program can run, branching at each step. The bug sits at the end of one of them."""
    wide, steps = 240, (2, 2, 3)
    levels, count = [[wide / 2]], 1
    for n in steps:
        count *= n
        levels.append([wide * (i + 0.5) / count for i in range(count)])
    y = (6, 48, 92, 140)
    routes = []
    for leaf in range(count):
        at, route = leaf, []
        for depth in range(len(steps), 0, -1):
            route.insert(0, (depth, at))
            at //= steps[depth - 1]
        routes.append(route)

    def edge(depth, at):
        x0, x1, y0, y1 = levels[depth - 1][at // steps[depth - 1]], levels[depth][at], y[depth - 1], y[depth]
        half = (y0 + y1) / 2
        return f"C{x0:.0f} {half:.0f} {x1:.0f} {half:.0f} {x1:.0f} {y1}"

    start = f"M{wide / 2:.0f} {y[0]}"
    line = lambda route, kind, wait: f'<path class="{kind}" pathLength="1" style="--wait:{wait:.2f}s" d="{start}{"".join(edge(*e) for e in route)}"/>'
    lines = "".join(line(route, "way", 0) for route in routes)
    end = {}
    for k, leaf in enumerate(tried):
        # Tests run one after the other. The checker goes through all the ways together.
        wait = 0.35 * k if arm == "rust" else 0.03 * k
        lines += line(routes[leaf], f"tried {arm}", wait)
        end[leaf] = wait + 0.6
    if bug in end:
        lines += line(routes[bug], f"tried found {arm}", end[bug] + 0.5)
    shape, size = ("dot", 13) if arm == "rust" else ("drop", 15)
    marks = ""
    for leaf, x in enumerate(levels[-1]):
        big = size * 1.5 if leaf == bug and leaf in end else size
        box = f'x="{x - big / 2:.1f}" y="{y[-1] + 1}" width="{big}" height="{big}"'
        kind = f"end {arm}" if leaf in end else "end"
        if leaf not in end and leaf != bug:
            marks += f'<circle class="missed" cx="{x:.1f}" cy="{y[-1] + 1 + size / 2}" r="2"/>'
            continue
        marks += f'<use href="#{shape}" {box} class="{kind}{" bug" if leaf == bug else ""}" style="--wait:{end.get(leaf, 0):.2f}s"/>'
    return f'<svg viewBox="0 0 {wide} 166" aria-hidden="true">{lines}{marks}</svg>'


def idea():
    bug = 7
    return (
        f'<div class="trees"><figure>{tree("rust", (1, 4, 10), bug)}<figcaption>Tests try some ways. <span>The bug stays hidden.</span></figcaption></figure>'
        f'<figure>{tree("blood", range(12), bug)}<figcaption>A proof tries them all. <span>There it is.</span></figcaption></figure></div>'
    )


def picture(dark):
    """The two trees as a file of their own, for the README."""
    ground, faint, ink, quiet, rust, blood = ("#0d1117", "#484f58", "#f0f6fc", "#9198a1", "#e9e9e6", "#e5243f") if dark else ("#ffffff", "#c9c9c5", "#1f2328", "#59636e", "#1d1d1d", "#dc1f3a")
    font = b64encode((HERE / "font/instrument-sans.woff2").read_bytes()).decode()
    symbols = re.search(r'<symbol id="dot".*?</symbol>\s*<symbol id="drop".*?</symbol>', (HERE / "template.html").read_text(), re.S)[0]
    style = f"""
@font-face {{ font-family: "Instrument Sans"; font-weight: 400 700; src: url(data:font/woff2;base64,{font}) format("woff2"); }}
text {{ font: 450 19px "Instrument Sans", system-ui, sans-serif; fill: {ink}; }} .quiet {{ fill: {quiet}; }}
.way, .tried {{ fill: none; stroke: {faint}; stroke-linecap: round; }} symbol {{ overflow: visible; }} svg {{ overflow: visible; }}
.tried {{ stroke-width: 1.5; }} .tried.rust {{ stroke: {rust}; }} .tried.blood {{ stroke: {blood}; }} .found {{ stroke-width: 3; }}
.missed {{ fill: {faint}; }} .end {{ fill: {ground}; stroke: {faint}; stroke-width: 1.5; }}
.end.rust {{ fill: {rust}; stroke: {rust}; }} .end.blood {{ fill: {blood}; stroke: {blood}; }} .end.bug {{ fill: {ground}; }}"""
    half = lambda x, arm, tried, first, second: (
        f'<svg x="{x}" y="8" width="300" height="208" {tree(arm, tried, 7)[5:]}<text x="{x + 2}" y="250">{first}</text><text class="quiet" x="{x + 2}" y="276">{second}</text>'
    )
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 660 290" width="660" height="290"><style>{style}</style>{symbols}'
        + half(0, "rust", (1, 4, 10), "Tests try some ways.", "The bug stays hidden.")
        + half(360, "blood", range(12), "A proof tries them all.", "There it is.")
        + "</svg>"
    )


def readme(text):
    """Puts the current numbers between the two marks in the README."""
    left = len(planned) * 2 - len(RUNS)
    n = Counter((r["solved"], o["solved"]) for r, o in matched() if r["task"] in HARD)
    news = (
        f"{len(RUNS)} of {len(planned) * 2} runs are done{', and the rest are still running' if left else ''}. "
        f"On the hard tasks, {n.total()} pairs are complete. A pair is the same model on the same task, once in each language.\n\n"
        "| Both hold | Only Rust holds | Only Blood holds | Both break |\n|:---:|:---:|:---:|:---:|\n"
        f"| {n[True, True]} | {n[True, False]} | {n[False, True]} | {n[False, False]} |"
    )
    return re.sub(r"(<!-- numbers -->).*?(<!-- end -->)", lambda m: f"{m[1]}\n{news}\n{m[2]}", text, flags=re.S)


def rows_of(marks):
    """One line of marks for each arm, Rust above Blood."""
    return '<div class="crowds" data-keys>' + "".join(f'<div class="crowd">{m}</div>' for m in marks if m) + "</div>"


def score(numbers):
    return '<span class="score">' + "".join(f'<span class="{a}">{n}</span>' for a, n in zip(ARMS, numbers)) + "</span>"


def pairs():
    names = {(True, True): "Both hold", (True, False): "Only Rust holds", (False, True): "Only Blood holds", (False, False): "Both break"}
    found = [r for r in matched() if r[0]["task"] in HARD]
    groups = {k: [p for p in found if (p[0]["solved"], p[1]["solved"]) == k] for k in names}
    return lines((names[k], heap(g), len(g)) for k, g in groups.items())


def hard():
    head = "".join(f"<th scope=col>{TASKS[t][0]}</th>" for t in HARD)
    body = ""
    for m in MODELS:
        levels = [e for e in EFFORTS if any((m, e, t) in planned for t in HARD)]
        for e in levels:
            name = f'<th scope=rowgroup rowspan="{len(levels)}">{MODELS[m]}</th>' if e == levels[0] else ""
            body += f'<tr{" class=first" if name else ""}>{name}<td class="level">{e}</td>{"".join(cell(model=m, effort=e, task=t) for t in HARD)}</tr>'
    return f'<table class="board" data-keys><colgroup><col class="names"><col class="levels"><col span="3"></colgroup><thead><tr><th colspan="2"><span class="unseen">Model and thinking level</span></th>{head}</tr></thead><tbody>{body}</tbody></table>'


def easy():
    models = [m for m in MODELS if any((m, "low", t) in planned for t in TASKS if t not in HARD)]
    head = "".join(f"<th scope=col>{MODELS[m]}</th>" for m in models)
    body = "".join(
        f'<tr class="first"><th scope=row>{name}<span class="about">, {about}</span></th>{"".join(cell(model=m, effort="low", task=t) for m in models)}</tr>'
        for t, (name, about) in TASKS.items() if t not in HARD
    )
    return f'<table class="board easy" data-keys><thead><tr><th><span class="unseen">Task</span></th>{head}</tr></thead><tbody>{body}</tbody></table>'


def said(arm, status):
    """Whether the rules held that the agents called proved, tested or unsure."""
    return Counter(r["rules"][rule] for r in pick(arm=arm) for rule, s in r["claims"].items() if s == status and rule in r["rules"])


def claims():
    out = ""
    for arm, status in (("blood", "proved"), ("rust", "tested")):
        seen = said(arm, status)
        marks = mark(arm) * seen[True] + mark(arm, False) * seen[False]
        out += f"<figure><figcaption>{ARMS[arm]} agents called {seen.total()} rules {status}. <span>{seen[False]} of them broke.</span></figcaption><div class=crowd>{marks}</div></figure>"
    return f'<div class="halves">{out}</div>'


def costs():
    """The middle run of each model and level, by time or by price. Only tasks that both arms have finished."""
    show = {"minutes": lambda v: f"{v:.0f} min", "cost": lambda v: f"${v:.2f}"}
    configs = [(m, e) for m in MODELS for e in EFFORTS if matched(model=m, effort=e)]
    middle = lambda k, m, e, a: median(p[list(ARMS).index(a)][k] or 0 for p in matched(model=m, effort=e))
    top = {k: max(middle(k, m, e, a) for m, e in configs for a in ARMS) for k in show}
    body = ""
    for m, e in configs:
        values = {a: {k: middle(k, m, e, a) for k in show} for a in ARMS}
        at = lambda a: ";".join(f"--{k}:{values[a][k] / top[k] * 100:.1f}" for k in show)
        marks = "".join(f'<i style="{at(a)}">{mark(a)}</i>' for a in ARMS)
        numbers = "".join(f'<td class="{a}">' + "".join(f'<span class="{k}">{f(values[a][k])}</span>' for k, f in show.items()) + "</td>" for a in ARMS)
        body += f'<tr><th scope=row>{MODELS[m]} <span>{e}</span></th><td><div class="track">{marks}</div></td>{numbers}</tr>'
    switch = "".join(f'<label><input type="radio" name="by" value="{k}"{" checked" if k == "minutes" else ""}><span>{name}</span></label>' for k, name in (("minutes", "Time"), ("cost", "Price")))
    head = "".join(f"<th scope=col>{name}</th>" for name in ARMS.values())
    return f'<div class="costs"><table><thead><tr><th colspan="2"><fieldset class="switch"><legend class="unseen">Compare by</legend>{switch}</fieldset></th>{head}</tr></thead><tbody>{body}</tbody></table></div>'


def bugs():
    found = Counter((b["found_by"], r["arm"]) for r in RUNS for b in r["bugs"])
    ways = sorted((w for w in WAYS if any(found[w, a] for a in ARMS)), key=lambda w: -sum(found[w, a] for a in ARMS))
    return lines((WAYS[w], rows_of(mark(a) * found[w, a] for a in ARMS), score(found[w, a] for a in ARMS)) for w in ways)


def thinking():
    """The same models at low and at high. Only once enough of them are through."""
    done = [m for m in MODELS if all(len([p for p in matched(model=m, effort=e) if p[0]["task"] in HARD]) == len(HARD) for e in ("low", "high"))]
    if len(done) < 3:
        return ""
    rows = [(e.capitalize(), sorted((p for m in done for p in matched(model=m, effort=e) if p[0]["task"] in HARD), key=lambda p: (-p[0]["solved"], -p[1]["solved"]))) for e in ("low", "high")]
    return lines((name, heap(ps), score(sum(p[k]["solved"] for p in ps) for k in (0, 1))) for name, ps in rows)


def path(r):
    if not r["solved"]:
        return "Handed in broken"
    points = r["history"]["points"]
    ends = [p["second"] for p in points[1:]] + [r["minutes"] * 60]
    stood = [p for p, end in zip(points, ends) if p["broken"] is not None and end - p["second"] >= STANDS]
    return "Repaired on the way" if stood and stood[0]["broken"] else "Right at once"


def repairs():
    """What the agents' own checking fixed. Only once most runs are replayed."""
    seen = [r for r in RUNS if r["history"]]
    if len(seen) < len(RUNS) / 2:
        return ""
    rows = {name: [r for r in seen if path(r) == name] for name in ("Right at once", "Repaired on the way", "Handed in broken")}
    return lines(
        (name, rows_of("".join(run(r) for r in rs if r["arm"] == a) for a in ARMS), score(sum(r["arm"] == a for r in rs) for a in ARMS)) for name, rs in rows.items()
    )


def table():
    """Every run, with both languages side by side. The rest of its numbers is in the sheet."""

    def half(**want):
        found = pick(**want)
        if not found:
            return '<td class="half"><span class="open"><span class="unseen">not run yet</span></span></td>'
        return "".join(f'<td class="half"><div>{run(r)}<span>{r["minutes"]:.0f} min</span><span class="quiet">{price(r) or "–"}</span></div></td>' for r in found[:1])

    groups = ""
    for m in MODELS:
        for e in EFFORTS:
            done = [t for t in TASKS if pick(model=m, effort=e, task=t)]
            rows = "".join(
                "<tr>" + (f'<th class="who" scope=rowgroup rowspan="{len(done)}">{MODELS[m]} <span class="quiet">{e}</span></th>' if t == done[0] else "")
                + f'<th scope=row>{TASKS[t][0]}</th>{"".join(half(model=m, effort=e, task=t, arm=a) for a in ARMS)}</tr>'
                for t in done
            )
            groups += f"<tbody>{rows}</tbody>" if rows else ""
    head = "".join(f"<th scope=col>{name}</th>" for name in ARMS.values())
    return f'<table class="all" data-keys><thead><tr><th colspan="2"><span class="unseen">Model and task</span></th>{head}</tr></thead>{groups}</table>'


def step(line):
    """One line of a trace: who, what, and what came back."""
    who, sign, what = re.match(r"(\w+ \d+|collector|)\s*(<-|:|)\s*(.*)", line, re.S).groups()
    if sign != ":":
        return [who, what[:200], "", "asked"]
    if what.split(" ")[0] in ("done", "gave_up", "ready", "ok", "rejected"):
        return [who, what[:200], "", "answer"]
    did, _, back = what.partition(" -> ")
    return [who, did[:200], back[:80], ""]


def price(r):
    return f"${r['cost']:.2f}" if r["cost"] else ""


def note(r):
    """What the reader should know about how a run ended."""
    late = "It was stopped at the 75-minute limit" + ("." if r["claims"] else ", before it wrote down what it had proved.")
    tight = "My laptop ran low on memory during this run. Two earlier tries were thrown away for the same reason, so this one counts."
    return " ".join([late] * r["timed_out"] + [tight] * bool(r["guard_kills"]))


def details():
    """Everything the page shows when a run is opened."""
    rules = {t: dict(re.findall(r"\*\*(R\d) (.+?)\.\*\*", (ROOT / f"tasks/{t}/TASK.md").read_text())) | {"R0": "Follows the protocol"} for t in TASKS}
    runs = [
        {
            "model": f"{MODELS[r['model']]} {r['effort']}", "task": r["task"], "arm": r["arm"], "built": r["built"], "episodes": r["episodes"],
            "rules": [[k, rules[r["task"]].get(k, ""), held, r["claims"].get(k, "")] for k, held in r["rules"].items()],
            "broken": {k: {"why": (d["why"] or "").replace("`", ""), "count": d["count"], "of": d["of"], "steps": len(d["trace"]), "trace": [step(s) for s in d["trace"][-STEPS:]]} for k, d in r["broken"].items()},
            "minutes": round(r["minutes"]), "cost": price(r) or "unknown", "note": note(r), "program": r["lines"]["program"], "tests": r["lines"]["tests"], "tokens": r["tokens"]["output"] if r["tokens"] else 0, "states": r["states"],
            "bugs": [[b["rule"], WAYS[b["found_by"]], b["what"]] for b in r["bugs"]],
        }
        for r in RUNS
    ]
    return json.dumps({"tasks": TASKS, "arms": ARMS, "runs": runs}, ensure_ascii=False, separators=(",", ":")).replace("</", "<\\/")


def facts():
    """The numbers in the running text, so that it can't drift away from the pictures."""
    ratio = lambda k: f"{median(o[k] / r[k] for r, o in matched() if o[k] and r[k]):.1f}"
    held = lambda a: f"{sum(r['solved'] for r in pick(arm=a) if r['task'] in HARD)} of {len([r for r in pick(arm=a) if r['task'] in HARD])}"
    only = Counter((r["solved"], o["solved"]) for r, o in matched() if r["task"] in HARD)
    if only[False, True] > only[True, False]:
        print("Blood is ahead now: rewrite the headline")
    return {
        "RUNS": len(RUNS), "PLANNED": len(planned) * 2, "DONE": f"{len(RUNS) / len(planned) / 2:.3f}", "EPISODES": f"{sum(r['episodes'] for r in RUNS):,}",
        "RUST_HELD": held("rust"), "BLOOD_HELD": held("blood"), "MORE_TIME": ratio("minutes"), "MORE_MONEY": ratio("cost"),
    }


def fill(text):
    font = b64encode((HERE / "font/instrument-sans.woff2").read_bytes()).decode()
    figures = {"IDEA": idea(), "PAIRS": pairs(), "HARD": hard(), "EASY": easy(), "THINKING": thinking(), "CLAIMS": claims(), "COSTS": costs(), "BUGS": bugs(), "REPAIRS": repairs(), "TABLE": table(), "DETAILS": details(), "FONT": font, "DOT": mark("rust"), "DROP": mark("blood"), "RING": mark("rust", False)}
    # A section whose figure has nothing to show yet is left out.
    text = re.sub(r"<section>(?:(?!</section>).)*?\{\{(\w+)\}\}\n</section>\n\n", lambda s: "" if figures.get(s[1]) == "" else s[0], text, flags=re.S)
    for name, value in (WORDS | facts() | figures).items():
        text = text.replace("{{" + name + "}}", str(value))
    for name, value in (facts() | figures).items():
        text = text.replace("{{" + name + "}}", str(value))
    return text


if __name__ == "__main__":
    TARGET.write_text(fill((HERE / "template.html").read_text()))
    if len(sys.argv) == 1:
        for name, dark in (("light", False), ("dark", True)):
            (HERE / f"idea-{name}.svg").write_text(picture(dark))
        (ROOT / "README.md").write_text(readme((ROOT / "README.md").read_text()))
    print(TARGET, len(RUNS), "runs")
