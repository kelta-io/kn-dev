#!/usr/bin/env bash
# Rebuilds results/ratelimit.md and results/verdicts.txt from the raw replica logs in
# results/raw (run-suite.sh calls this at the end; it can be rerun on its own).
#
# "budget in span" is rate x span (+ the burst when the check counts it) and is the error's
# denominator. "ideal GCRA" is what one central limiter would admit for the same per-second
# arrivals (full at t=0, refilled at the rate, holding at most the burst): the expected value.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
B="$root/target/release/kn-spike-h"
P="$root/plans"
R="$root/results"
RAW="$R/raw"

{ echo "| scenario | check | window | offered | accepted | budget in span | ideal GCRA | error (of budget) | result |"
  echo "|---|---|---|---|---|---|---|---|---|"; } > "$R/ratelimit.md"
: > "$R/verdicts.txt"

# rl <label> <plan> <dir> [extra report args]: merge the replica logs of one scenario.
rl() {
  local label="$1" plan="$2" dir="$3"; shift 3
  [[ -d $dir ]] || return 0
  local logs; logs="$(ls "$dir"/r*.log | paste -sd,)"
  "$B" rl-report --plan "$P/$plan.json" --logs "$logs" --label "$label" --out "$R/ratelimit.md" \
    --verdict "$R/verdicts.txt" "$@"
}

rl "overload 2x, sync" overload-2x "$RAW/rl-ov-sync"
rl "overload 2x, static 1/N (baseline)" overload-2x "$RAW/rl-ov-static" --informational
rl "overload 2x, local (baseline)" overload-2x "$RAW/rl-ov-local" --informational
rl "near 1.2x, sync" near-1.2x "$RAW/rl-near-sync"
rl "near 1.2x, static 1/N (baseline)" near-1.2x "$RAW/rl-near-static" --informational
rl "under 0.8x, sync" under-0.8x "$RAW/rl-under-sync"
rl "per-user + per-IP + exempt, sync" per-user-ip "$RAW/rl-user-ip"
rl "lockout regression 10x, sync" lockout-10x "$RAW/rl-lockout"
rl "burst (window burst), sync" burst-window "$RAW/rl-burst-sync"
rl "burst (window burst), local (baseline)" burst-window "$RAW/rl-burst-local" --informational
rl "join/leave/crash 1.5x, sync" join-leave "$RAW/rl-join-leave"
rl "NATS outage 70-85 s + demand shift at 75 s, sync" outage-shift "$RAW/outage/shift"
rl "NATS outage 70-85 s, steady 1.5x, sync" outage-steady "$RAW/outage/steady"
