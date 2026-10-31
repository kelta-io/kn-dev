#!/usr/bin/env python3
"""Print the FAILURE / WARNING / INTERRUPTED entries of one suite test module log.
Usage: scripts/module-log.py <module-id> [all]"""
import json, ssl, sys, urllib.request
ctx = ssl.create_default_context(); ctx.check_hostname = False; ctx.verify_mode = ssl.CERT_NONE
mid = sys.argv[1]; show_all = len(sys.argv) > 2
with urllib.request.urlopen(f"https://127.0.0.1:8443/api/log/{mid}", context=ctx) as r:
    entries = json.load(r)
for e in entries:
    res = e.get("result")
    if show_all or res in ("FAILURE", "WARNING", "REVIEW", "SKIPPED") or e.get("msg", "").startswith("Test"):
        extra = {k: v for k, v in e.items() if k not in ("_id", "testId", "src", "time", "testOwner", "msg", "result", "requirements", "blockId", "startBlock", "http")}
        print(f"[{res}] {e.get('src')}: {e.get('msg')}")
        if extra and (res in ("FAILURE", "WARNING") or show_all):
            print("    " + json.dumps(extra)[:1500])
