#!/usr/bin/env python3
"""Summarise one plan run: per-module result and condition counts, from the suite's API.
Usage: scripts/summarize.py <plan-id> <out.json>"""
import collections, json, ssl, sys, urllib.request

ctx = ssl.create_default_context(); ctx.check_hostname = False; ctx.verify_mode = ssl.CERT_NONE
BASE = "https://127.0.0.1:8443/api"

def get(path):
    with urllib.request.urlopen(BASE + path, context=ctx) as r:
        return json.load(r)

plan_id, out = sys.argv[1], sys.argv[2]
plan = get(f"/plan/{plan_id}")
modules, totals = [], collections.Counter()
for m in plan["modules"]:
    for inst in m.get("instances", []):
        info = get(f"/info/{inst}")
        log = get(f"/log/{inst}")
        conds = collections.Counter(e.get("result") for e in log if e.get("result"))
        flagged = [{"result": e["result"], "condition": e.get("src"), "msg": e.get("msg")}
                   for e in log if e.get("result") in ("FAILURE", "WARNING", "REVIEW", "SKIPPED", "INTERRUPTED")]
        modules.append({"module": m["testModule"], "variant": m.get("variant"), "id": inst,
                        "status": info.get("status"), "result": info.get("result"),
                        "conditions": dict(conds), "flagged": flagged})
        totals[info.get("result")] += 1
summary = {"plan": plan.get("planName"), "plan_id": plan_id, "variant": plan.get("variant"),
           "started": plan.get("started"), "version": plan.get("version"),
           "module_results": dict(totals), "modules": modules}
with open(out, "w") as f:
    json.dump(summary, f, indent=2)
print(json.dumps({"plan": summary["plan"], "module_results": summary["module_results"]}))
