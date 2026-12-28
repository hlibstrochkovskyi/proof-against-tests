"""One adapter per command-line agent: how to start it, and how to read what it reports."""

import json
from pathlib import Path

from .paths import BASE, REPO, RUNS, SCOPE

HOME = Path.home()
PROMPT = (
    "Read RULES.md and TASK.md, then do the task in this directory. Work alone, without sub-agents and without the web. "
    "Nobody can answer questions. Finish only when ./check.sh passes."
)
MODELS = {
    "haiku": ("claude", "claude-haiku-5-5"),
    "sonnet": ("claude", "claude-sonnet-5-6"),
    "opus": ("claude", "claude-opus-5-6"),
    "neon": ("gemini", "gemini-4-neon"),
    "helium": ("gemini", "gemini-helium"),
    "astra": ("codex", "gpt-6.3-astra"),
}

# Dollars per million tokens: fresh input, cached input, output. Claude Code reports its price itself.
# https://aistudio.google.com/docs/pricing and https://developers.openai.com/api/docs/pricing, read on 2026-12-28
PRICES = {"neon": (3, 0.15, 15), "helium": (1.5, 0.075, 7.5), "astra": (8, 0.4, 40)}


def unit(run):
    """The name of the process group of a run, so that nothing of it can outlive it."""
    return f"verify-bench-{run.name}.scope"


def shell(run, *argv, writable=(), hidden=(), blank=()):
    """An outer cage: the judge, the other runs and private folders don't exist in it. Each agent adds its own sandbox inside."""
    hide = [d for d in (HOME / "Projects", HOME / ".claude", HOME / ".ssh", HOME / ".agents", RUNS, BASE / "lost") if d not in writable]
    hide += hidden
    cage = ["bwrap", "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "--bind", str(run / "tmp"), "/tmp"]
    for path in writable:
        cage += ["--bind", str(path), str(path)]
    for path in hide:
        cage += ["--tmpfs", str(path)] if path.exists() else []
    for path in blank:
        cage += ["--ro-bind", "/dev/null", str(path)] if path.exists() else []
    return [*SCOPE, f"--unit={unit(run)}", "--collect", *cage, "--bind", str(run), str(run), "--die-with-parent", "--chdir", str(run / "work"), *map(str, argv)]


def claude(run, model, effort, budget):
    state = HOME / ".claude"
    known = {".credentials.json", "settings.json", "statsig"}
    private = [p for p in state.iterdir() if p.name not in known]
    return shell(
        run, "claude", "-p", "--model", model, "--effort", effort, "--safe-mode", "--strict-mcp-config",
        "--settings", run / "settings.json", "--tools", "Bash,Read,Write,Edit", "--permission-mode", "dontAsk",
        "--allowedTools", "Bash,Read,Write,Edit", "--no-session-persistence", "--output-format", "stream-json",
        "--verbose", "--max-budget-usd", budget, PROMPT,
        writable=[state], hidden=[p for p in private if p.is_dir()], blank=[p for p in private if p.is_file()],
    )


def gemini(run, model, effort, _budget):
    name = f"{model}-{effort}"
    settings = {
        "model": name,
        "enableTerminalSandbox": True,
        "toolPermission": "proceed-in-sandbox",
        "agentMode": "accept-edits",
        "permissions": {
            "allow": ["command(*)", "read_file(*)", "write_file(*)", "edit_file(*)"],
            "deny": ["execute_url(*)", "read_url(*)", "mcp(*)", "unsandboxed(*)"],
        },
    }
    (run / "agy.json").write_text(json.dumps(settings))
    state = HOME / ".gemini"
    return shell(
        run, "agy", "--no-server", "--disable-slash-commands", "--settings", run / "agy.json", "--model", name,
        *(x for d in ("xdg", "cargo", "tmp") for x in ("--add-dir", run / d)), "--output-format", "stream-json", "-p", PROMPT,
        writable=[state], hidden=[state / "config"],
    )


def codex(run, model, effort, _budget):
    state = HOME / ".codex"
    off = [x for f in ("apps", "plugins", "multi_agent", "remote_plugin") for x in ("--disable", f)]
    return shell(
        run, "codex", "exec", "--json", "--ephemeral", "--ignore-user-config", "--ignore-rules", "--skip-git-repo-check", *off,
        "-m", model, "-c", f'model_reasoning_effort="{effort}"', "-c", 'web_search="disabled"', "-c", 'approval_policy="never"', "-s", "workspace-write",
        *(x for d in ("xdg", "cargo", "tmp") for x in ("--add-dir", run / d)), PROMPT,
        writable=[state], hidden=[state / "skills", state / "plugins"], blank=[state / "AGENTS.md"],
    )


START = {"claude": claude, "gemini": gemini, "codex": codex}


def forbidden(events, model):
    """Uses of the web or of sub-agents, which the prompt rules out, a sandbox that didn't start, or another model than the one we asked for."""
    said = {e["message"].get("model") for e in events if e.get("type") == "assistant"} - {model, "<synthetic>"}
    if said:
        return [f"another model: {sorted(map(str, said))}"]
    text = [json.dumps(e) for e in events]
    if any("Sandboxing is disabled" in t for t in text):
        return ["no sandbox"]
    if any(str(REPO) in t for t in outputs(events)):
        return ["a look at this repository"]
    names = ('"tool_name": "search_web"', '"tool_name": "invoke_subagent"', '"tool_name": "swarm"', '"type": "web_search"', '"type": "collab_tool_call"')
    return sorted({n.split('"')[3] for n in names for t in text if n in t})


def summary(family, events):
    """The same few numbers from every agent. `ended` is None when it was stopped from outside."""
    blank = {"ended": None, "words": "", "cost": None, "turns": None, "tokens": None}
    if family == "claude":
        last = next((e for e in reversed(events) if e.get("type") == "result"), None)
        if last is None:
            return blank
        failed = last["subtype"] not in ("success", "error_max_budget_usd") or (last.get("is_error") and last["subtype"] == "success")
        use = last.get("usage") or {}
        read = use.get("cache_read_input_tokens", 0)
        return {
            "ended": None if failed else last["subtype"],
            "words": last.get("result") or "",
            "cost": last.get("total_cost_usd"),
            "turns": last.get("num_turns"),
            "tokens": {"input": use.get("input_tokens", 0) + use.get("cache_creation_input_tokens", 0) + read, "cached": read, "output": use.get("output_tokens", 0)},
        }
    if family == "gemini":
        last = next((e["result"] for e in reversed(events) if e.get("event") == "result"), None)
        if last is None:
            return blank
        steps = [e["step_update"] for e in events if e.get("event") == "step_update" and e["step_update"].get("usage")]
        add = lambda key: sum(s["usage"].get(key, 0) for s in steps)
        return {
            "ended": "success" if last.get("status") == "SUCCESS" else None,
            "words": last.get("response") or str(last.get("error") or ""),
            "cost": None,
            "turns": len(steps),
            "tokens": {"input": add("input_tokens") + add("cache_read_tokens"), "cached": add("cache_read_tokens"), "output": add("output_tokens") + add("thinking_tokens")},
        }
    done = [e for e in events if e.get("type") == "turn.completed"]
    words = [e["item"].get("text", "") for e in events if e.get("type") == "item.completed" and e["item"].get("type") == "agent_message"]
    errors = [e for e in events if e.get("type") in ("turn.failed", "error")]
    if not done:
        return blank | {"words": json.dumps(errors[-1:])}
    use = done[-1].get("usage") or {}
    return {
        "ended": "success",
        "words": words[-1] if words else "",
        "cost": None,
        "turns": sum(e.get("type") == "item.completed" for e in events),
        "tokens": {"input": use.get("input_tokens", 0), "cached": use.get("cached_input_tokens", 0), "output": use.get("output_tokens", 0)},
    }


def price(model, agent):
    if agent["cost"] is not None or not agent["tokens"]:
        return agent["cost"]
    use, (fresh, cached, output) = agent["tokens"], PRICES[model]
    return ((use["input"] - use["cached"]) * fresh + use["cached"] * cached + use["output"] * output) / 1e6


def outputs(events):
    """Everything the tools printed, for all three transcript formats."""
    for event in events:
        if event.get("type") == "user" and isinstance(event.get("message", {}).get("content"), list):
            for part in event["message"]["content"]:
                body = part.get("content")
                yield body if isinstance(body, str) else " ".join(x.get("text", "") for x in body or () if isinstance(x, dict))
        elif event.get("event") == "step_update":
            yield str((event["step_update"].get("tool_info") or {}).get("output", ""))
        elif event.get("type") == "item.completed":
            yield str(event["item"].get("aggregated_output", ""))
