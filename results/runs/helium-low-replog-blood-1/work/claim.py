"""Checks the shape of CLAIM.json against the rules listed in TASK.md."""

import json
import re
import sys

STATUS = ("proved", "tested", "unsure")
FOUND = ("model", "random test", "unit test", "compiler or lint", "reading")


def problems(rules, claim):
    if set(claim) != {"rules", "bugs"}:
        yield 'the top level needs exactly "rules" and "bugs"'
        return
    if set(claim["rules"]) != set(rules):
        yield f"rules must be exactly {', '.join(rules)}"
    for name, entry in claim["rules"].items():
        if set(entry) != {"status", "how"} or entry["status"] not in STATUS:
            yield f"{name} needs a status out of {STATUS} and a how"
    for k, bug in enumerate(claim["bugs"]):
        if set(bug) != {"rule", "found_by", "what"} or bug["found_by"] not in FOUND or bug["rule"] not in [*rules, "other"]:
            yield f"bug {k + 1} needs a rule, a what and a found_by out of {FOUND}"


def main():
    rules = re.findall(r"\*\*(R\d+)", open("TASK.md").read())
    try:
        found = list(problems(rules, json.load(open("CLAIM.json"))))
    except (OSError, ValueError) as error:
        found = [str(error)]
    for line in found:
        print(f"check: CLAIM.json: {line}", file=sys.stderr)
    sys.exit(bool(found))


main()
