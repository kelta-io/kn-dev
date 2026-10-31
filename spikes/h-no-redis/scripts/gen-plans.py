#!/usr/bin/env python3
"""Writes the rate-limit scenario plans (plans/*.json) consumed by `kn-spike-h edge`.

Tenants: tbig = 1 728 000 calls/day -> 30 000 per 5 min = 100 req/s = 6 000/min;
         tsmall = 100 000 calls/day (today's default) -> 1 735 per 5 min = 5.78 req/s = 347/min.
Rates below are the *total* offered load; `split` spreads it over replicas.
"""
import json, os, sys

out = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "plans")
R_BIG = 30000 / 300
R_SMALL = 1735 / 300
DAY = {"tbig": 1728000, "tsmall": 100000}
TENANT_FLOWS = {"tbig": {"kind": "tenant", "tenant": "tbig", "users": 50},
                "tsmall": {"kind": "tenant", "tenant": "tsmall", "users": 20}}


def split(total, shares, frm, to):
    return {rid: [[frm, to, round(total * s, 4)]] for rid, s in shares.items()}


def tenant_plan(mult, duration, burst=10.0):
    rates = {}
    for rid, s in {"r1": 0.7, "r2": 0.2, "r3": 0.1}.items():
        rates[rid] = {"tbig": [[0, duration, round(R_BIG * mult * s, 4)]],
                      "tsmall": [[0, duration, round(R_SMALL * mult * s, 4)]]}
    return {"api_calls_per_day": DAY, "burst": burst, "flows": TENANT_FLOWS, "rates": rates,
            "duration_s": duration,
            "checks": [{"name": "tbig (100/s)", "flows": ["tbig"], "budget": "tenant:tbig"},
                       {"name": "tsmall (5.78/s)", "flows": ["tsmall"], "budget": "tenant:tsmall"}]}


def write(name, plan):
    with open(os.path.join(out, name + ".json"), "w") as f:
        json.dump(plan, f, indent=1)


write("overload-2x", tenant_plan(2.0, 240))
write("near-1.2x", tenant_plan(1.2, 180))
write("under-0.8x", tenant_plan(0.8, 180))

# Per-user window, per-IP window, exempt CIDR.
shares = {"r1": 0.7, "r2": 0.2, "r3": 0.1}
even = {"r1": 1 / 3, "r2": 1 / 3, "r3": 1 / 3}
rates = {rid: {} for rid in shares}
for flow, total, sp in [("hammer", 3 * R_BIG, shares), ("userb", 5.0, even), ("userc", 2.0, even),
                        ("webhook", 20.0, shares), ("exempt", 30.0, shares)]:
    for rid, s in sp.items():
        rates[rid][flow] = [[0, 180, round(total * s, 4)]]
write("per-user-ip", {
    "api_calls_per_day": DAY, "burst": 10.0, "exempt": "10.0.0.0/8",
    "flows": {"hammer": {"kind": "tenant", "tenant": "tbig", "user": "hammer@example.test"},
              "userb": {"kind": "tenant", "tenant": "tbig", "user": "b@example.test"},
              "userc": {"kind": "tenant", "tenant": "tbig", "user": "c@example.test"},
              "webhook": {"kind": "ip", "path": "/api/webhooks/flow-1", "ip": "203.0.113.7"},
              "exempt": {"kind": "ip", "path": "/api/webhooks/flow-1", "ip": "10.1.1.1"}},
    "rates": rates, "duration_s": 180,
    "checks": [{"name": "hammer user (3x tenant) -> 0.9 x tenant", "flows": ["hammer"], "budget": "user:tbig"},
               {"name": "quiet user b (5/s)", "flows": ["userb"], "budget": "none"},
               {"name": "quiet user c (2/s)", "flows": ["userc"], "budget": "none"},
               {"name": "tenant total", "flows": ["hammer", "userb", "userc"], "budget": "tenant:tbig"},
               {"name": "per-IP /api/webhooks (4x)", "flows": ["webhook"], "budget": "ip:/api/webhooks/flow-1"},
               {"name": "exempt CIDR (6x)", "flows": ["exempt"], "budget": "none"}]})

# Lockout regression: hammer at 10x for 3 min, then a trickle must pass at once.
rates = {rid: {"tsmall": [[0, 180, round(10 * R_SMALL * s, 4)], [181, 200, round(1.0 * s, 4)]]}
         for rid, s in shares.items()}
write("lockout-10x", {"api_calls_per_day": DAY, "burst": 10.0, "flows": {"tsmall": TENANT_FLOWS["tsmall"]},
                      "rates": rates, "duration_s": 200,
                      "checks": [{"name": "tsmall hammered 10x", "flows": ["tsmall"], "budget": "tenant:tsmall"},
                                 {"name": "trickle after the hammer stops", "flows": ["tsmall"], "budget": "none",
                                  "span": [182, 200]}]})

# Join / leave / crash, 1.5x overload.
seg = {"r1": [[0, 60, .7], [60, 120, .5], [120, 180, .55], [180, 240, .7], [240, 300, .4]],
       "r2": [[0, 60, .2], [60, 120, .2], [120, 180, .25], [180, 300, .3]],   # kill -9 at 180
       "r3": [[0, 60, .1], [60, 120, .1]],                                    # graceful leave at 120
       "r4": [[60, 120, .2], [120, 180, .2], [180, 240, .3], [240, 300, .3]],  # joins at 60
       "r5": [[240, 300, .3]]}                                                # joins at 240
rates = {rid: {"tbig": [[a, b, round(1.5 * R_BIG * s, 4)] for a, b, s in segs],
               "tsmall": [[a, b, round(1.5 * R_SMALL * s, 4)] for a, b, s in segs]} for rid, segs in seg.items()}
p = {"api_calls_per_day": DAY, "burst": 10.0, "flows": TENANT_FLOWS, "rates": rates, "duration_s": 300,
     "checks": tenant_plan(1, 1)["checks"]}
write("join-leave", p)

# Burst: idle, then 3x the window budget within 2 s, then a steady 2x overload.
B = 1735
rates = {rid: {"tsmall": [[20, 22, round(3 * B / 2 * s, 4)], [40, 100, round(2 * R_SMALL * s, 4)]]}
         for rid, s in shares.items()}
write("burst-window", {"api_calls_per_day": DAY, "burst": "window", "flows": {"tsmall": TENANT_FLOWS["tsmall"]},
                       "rates": rates, "duration_s": 100,
                       "checks": [{"name": "burst of 3 x window (idle buckets)", "flows": ["tsmall"],
                                   "budget": "tenant:tsmall", "span": [20, 25], "with_burst": True},
                                  {"name": "steady 2x after the burst", "flows": ["tsmall"],
                                   "budget": "tenant:tsmall", "span": [50, 100]}]})

# NATS outage at t=70..85 with a demand shift at 75 (shares are frozen while NATS is gone).
seg = {"r1": [[0, 75, .7], [75, 180, .4]], "r2": [[0, 180, .2]], "r3": [[0, 75, .1], [75, 180, .4]]}
rates = {rid: {"tbig": [[a, b, round(1.5 * R_BIG * s, 4)] for a, b, s in segs],
               "tsmall": [[a, b, round(1.5 * R_SMALL * s, 4)] for a, b, s in segs]} for rid, segs in seg.items()}
write("outage-shift", {"api_calls_per_day": DAY, "burst": 10.0, "flows": TENANT_FLOWS, "rates": rates,
                       "duration_s": 180, "checks": tenant_plan(1, 1)["checks"] + [
                           {"name": "tbig during outage + shift (70-100 s)", "flows": ["tbig"],
                            "budget": "tenant:tbig", "span": [70, 100]}]})
write("outage-steady", tenant_plan(1.5, 180))
print("plans written to", os.path.normpath(out), file=sys.stderr)
