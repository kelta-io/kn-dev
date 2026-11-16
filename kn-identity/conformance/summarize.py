#!/usr/bin/env python3
"""Summarise one plan run from the suite's API and apply the gate (spec p1/09a Q2, p1/09b Q17).

Usage: summarize.py <api base> <plan id> <basic|logout|config> <expected-skips.json>
                    <accepted-warnings.json> <out.json>

Writes the per-module result, its condition counts and every flagged condition to <out.json>,
prints one line per module, and exits 1 when the gate fails:

- basic, logout: every module FINISHED; no FAILURE condition; no WARNING condition that
  accepted-warnings.json does not accept; no module FAILED, INTERRUPTED or UNKNOWN; a module
  WARNING only when each of its WARNING conditions is accepted; a SKIPPED module only if
  expected-skips.json lists it. REVIEW passes: only a certification submission needs its
  screenshots.
- config: every module FINISHED and PASSED.

accepted-warnings.json lists WARNING conditions by name (spec p1/09a Q2, Claims): each entry has
`condition`, `modules` (module names, or "*") and, optionally, `missing-items-within`: then the
condition's `missing_items` must all be in that list, so a claim that should be served still
fails the gate.

Runs inside the runner container, on the suite's network; the suite's certificate is
self-signed, so it is not verified. Standard library only.
"""

import collections
import json
import ssl
import sys
import urllib.request

FLAGGED = ("FAILURE", "WARNING", "REVIEW", "SKIPPED", "INTERRUPTED")
# Log entry fields that say nothing about the finding.
NOISE = {"_id", "testId", "testOwner", "time", "blockId", "startBlock", "src", "result", "msg"}
MAX_FIELD_CHARS = 2000
TIMEOUT_SECONDS = 30


def details(entry):
    """The entry's own fields (the condition's arguments), each cut to MAX_FIELD_CHARS."""
    out = {}
    for k, v in entry.items():
        if k in NOISE:
            continue
        text = json.dumps(v)
        out[k] = v if len(text) <= MAX_FIELD_CHARS else text[:MAX_FIELD_CHARS] + "…"
    return out


def accepted(rules, module, entry):
    """Whether a WARNING log entry of `module` is accepted by one of `rules`."""
    for rule in rules:
        if entry.get("src") != rule["condition"]:
            continue
        if "*" not in rule["modules"] and module not in rule["modules"]:
            continue
        within = rule.get("missing-items-within")
        if within is not None:
            missing = entry.get("missing_items")
            if not isinstance(missing, list) or not set(missing) <= set(within):
                continue
        return True
    return False


def main():
    base, plan_id, kind, skips_file, accepted_file, out = sys.argv[1:7]
    ctx = ssl.create_default_context()
    ctx.check_hostname = False
    ctx.verify_mode = ssl.CERT_NONE

    def get(path):
        with urllib.request.urlopen(base + path, context=ctx, timeout=TIMEOUT_SECONDS) as r:
            return json.load(r)

    with open(skips_file) as f:
        expected_skips = {s["test-name"] for s in json.load(f)}
    with open(accepted_file) as f:
        accepted_rules = json.load(f)

    plan = get(f"/plan/{plan_id}")
    modules, totals, problems = [], collections.Counter(), []
    for m in plan["modules"]:
        instances = m.get("instances") or []
        if not instances:
            problems.append(f"{m['testModule']}: never ran")
        for inst in instances:
            info = get(f"/info/{inst}")
            log = get(f"/log/{inst}")
            conditions = collections.Counter(e.get("result") for e in log if e.get("result"))
            name, status, result = m["testModule"], info.get("status"), info.get("result")
            flagged = [
                {
                    "result": e["result"], "condition": e.get("src"), "msg": e.get("msg"),
                    "accepted": e["result"] == "WARNING" and accepted(accepted_rules, name, e),
                    "details": details(e),
                }
                for e in log
                if e.get("result") in FLAGGED
            ]
            modules.append({
                "module": name, "variant": m.get("variant"), "id": inst, "status": status,
                "result": result, "conditions": dict(conditions), "flagged": flagged,
            })
            totals[result] += 1
            if status != "FINISHED":
                problems.append(f"{name}: status {status}")
            if kind == "config":
                if result != "PASSED":
                    problems.append(f"{name}: {result}")
                continue
            if conditions.get("FAILURE"):
                problems.append(f"{name}: {conditions['FAILURE']} FAILURE condition(s)")
            accepted_warnings = sum(1 for f in flagged if f["accepted"])
            unaccepted = conditions.get("WARNING", 0) - accepted_warnings
            if unaccepted:
                problems.append(f"{name}: {unaccepted} WARNING condition(s) not accepted")
            if result in ("FAILED", "INTERRUPTED", "UNKNOWN", None) or (
                result == "WARNING" and (unaccepted or not accepted_warnings)
            ):
                problems.append(f"{name}: {result}")
            if result == "SKIPPED" and name not in expected_skips:
                problems.append(f"{name}: SKIPPED, not in expected-skips.json")

    summary = {
        "plan": plan.get("planName"), "plan_id": plan_id, "variant": plan.get("variant"),
        "started": plan.get("started"), "version": plan.get("version"), "kind": kind,
        "module_results": dict(totals), "gate": "pass" if not problems else "fail",
        "problems": problems, "modules": modules,
    }
    with open(out, "w") as f:
        json.dump(summary, f, indent=2)
    for m in modules:
        counts = ", ".join(f"{k} {v}" for k, v in sorted(m["conditions"].items()))
        print(f"  {m['result'] or '?':<8} {m['module']}  ({counts})")
    print(f"{kind}: {dict(totals)}; gate {summary['gate']}")
    for p in problems:
        print(f"  gate: {p}")
    for m in modules:
        for f in m["flagged"]:
            if f["result"] in ("FAILURE", "WARNING"):
                label = f"{f['result']} (accepted)" if f["accepted"] else f["result"]
                print(f"  {label} {m['module']}: {f['condition']}: {(f['msg'] or '')[:300]}")
    return 0 if not problems else 1


if __name__ == "__main__":
    sys.exit(main())
