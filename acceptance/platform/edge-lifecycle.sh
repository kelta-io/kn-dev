#!/usr/bin/env bash
# P1.10 — the edge's readiness does not lie, and its listeners trust only what they should
# (spec: kn-dev/specs/p1/10-edge.md, "Startup, readiness and shutdown", "Listeners and trust";
# R18, R20, C19, C20; reviewed 2026-11-01).
#
# Kelta Next only (spec §6). It needs slice 10: with KN_SLICES set and
# without 10, every case prints SKIP "runs when 10 lands". Its first run is the Phase 1 gate
# (acceptance/gate/p1.yaml, kn-dev spec p1/12): the lifecycle group on the split stack, last, since it
# stops services; the PROXY group is not a gate case. README.md in this folder has its status.
# Two groups:
#
# Lifecycle (needs a split compose stack: kn-edge, kn-core and NATS as separate services; the
# all-in-one `kn` starts the edge and core together, so it cannot run these):
#   1. readiness stays 503 while core is down at start: stop the edge and core, start the edge
#      alone; for HOLD_SECONDS liveness answers 200 (on the health listener when set, and on the
#      public listener: review 2026-11-01, finding 6, health is built in on every listener and
#      answers before the route table loads), readiness and a public request answer 503, and
#      the container keeps running;
#   2. ready once core is up: start core; readiness answers 200 within RECOVER_SECONDS;
#   3. readiness stays 200 when NATS goes down after start: stop NATS; for HOLD_SECONDS
#      readiness answers 200 and an edge-local route still answers; NATS is started again.
#
# PROXY (needs a stack whose edge runs KN_EDGE_PROXY_PROTOCOL=required, reached from a host that
# is not in edge.proxy-protocol.trusted-senders):
#   4. a direct connection is refused when PROXY is required: a plain HTTP request to the public
#      listener gets no HTTP answer (the connection is closed);
#   5. the health listener answers without PROXY: liveness and readiness on KN_EDGE_HEALTH_PORT
#      answer 200 to a plain request.
#
# Environment:
#   EDGE_URL         required. The edge's public listener as seen from here, without a slug.
#   HEALTH_URL       the health listener (KN_EDGE_HEALTH_PORT) as seen from here. Required for
#                    the PROXY group; the lifecycle group uses it when set, else EDGE_URL.
#   CASES            "lifecycle", "proxy" or "lifecycle,proxy" (default lifecycle).
#   EDGE_SERVICE     compose service of the edge (default kn-edge).
#   CORE_SERVICE     compose service of core (default kn-core).
#   NATS_SERVICE     compose service of NATS (default nats).
#   COMPOSE          compose command (default "docker compose").
#   HOLD_SECONDS     how long a dependency stays down (default 20).
#   RECOVER_SECONDS  time allowed to become ready after core returns (default 60).
#   KN_PHASE, KN_SLICES
#                    the slice gate, as in the other scripts here (README.md).
#
# Output: one line per case, PASS, FAIL or SKIP, then the case name, then any detail. Exits
# non-zero only when a case failed (P1.02's convention). Needs bash 3.2+, curl, docker compose v2.
set -euo pipefail
# A failure inside `$(…)` stops the script. macOS's bash 3.2 has no inherit_errexit; its posix mode
# does the same, but allows no `<(…)` and keeps `VAR=x function`'s VAR after the call.
shopt -s inherit_errexit 2>/dev/null || set -o posix

LIFECYCLE_CASES=(
  "readiness stays 503 while core is down at start"
  "ready once core is up"
  "readiness stays 200 when NATS goes down after start"
)
PROXY_CASES=(
  "a direct connection is refused when PROXY is required"
  "the health listener answers without PROXY"
)

# The slice gate (../api/support/tenancy.ts `slicesBuilt`): "9a" and "09a" name the same slice.
NEEDED_SLICES=(10)
slice_id() {
  local id; id="$(printf '%s' "$1" | tr '[:upper:]' '[:lower:]')"
  id="${id//[[:space:]]/}"
  if [[ "$id" =~ ^[0-9][a-z]?$ ]]; then id="0$id"; fi
  printf '%s' "$id"
}
if [[ -n "${KN_SLICES:-}" ]] && (( ${KN_PHASE:-1} < 2 )); then
  BUILT_SLICES=' '
  IFS=',' read -r -a LISTED_SLICES <<<"$KN_SLICES"
  for listed in "${LISTED_SLICES[@]}"; do BUILT_SLICES+="$(slice_id "$listed") "; done
  for needed in "${NEEDED_SLICES[@]}"; do
    if [[ "$BUILT_SLICES" != *" $needed "* ]]; then
      for case_name in "${LIFECYCLE_CASES[@]}" "${PROXY_CASES[@]}"; do
        printf 'SKIP   %s: %s\n' "$case_name" "runs when 10 lands (KN_SLICES=$KN_SLICES)"
      done
      exit 0
    fi
  done
fi

EDGE_URL="${EDGE_URL:?set EDGE_URL}"
EDGE_URL="${EDGE_URL%/}"
HEALTH_URL="${HEALTH_URL:-}"
HEALTH_URL="${HEALTH_URL%/}"
CASES="${CASES:-lifecycle}"
EDGE_SERVICE="${EDGE_SERVICE:-kn-edge}"
CORE_SERVICE="${CORE_SERVICE:-kn-core}"
NATS_SERVICE="${NATS_SERVICE:-nats}"
COMPOSE="${COMPOSE:-docker compose}"
HOLD_SECONDS="${HOLD_SECONDS:-20}"
RECOVER_SECONDS="${RECOVER_SECONDS:-60}"
read -r -a COMPOSE_CMD <<<"$COMPOSE"
FAILURES=0

pass() { printf 'PASS   %s\n' "$1"; }
fail() { printf 'FAIL   %s: %s\n' "$1" "$2"; FAILURES=$((FAILURES + 1)); }
skip() { printf 'SKIP   %s: %s\n' "$1" "$2"; }

runs() { [[ ",$CASES," == *",$1,"* ]]; }

# code_of <url>: the HTTP status, or 000 when there was no HTTP answer.
code_of() { curl -s -o /dev/null -w '%{http_code}' -m 3 "$1" || true; }

compose() { timeout 90 "${COMPOSE_CMD[@]}" "$@" >/dev/null; }

container_state() {
  local id
  id="$(timeout 20 "${COMPOSE_CMD[@]}" ps -q "$EDGE_SERVICE")"
  [[ -n "$id" ]] || { echo "none"; return; }
  docker inspect -f '{{.State.Status}} {{.RestartCount}}' "$id"
}

# Brings the stack back whatever happened: NATS and core started, the edge up. `--no-deps`, as the
# lifecycle's own `up`: without it compose may recreate every dependency it finds changed (the
# database too), and the 90 s bound kills that recreate halfway, leaving the stack down for every
# suite after this one.
# shellcheck disable=SC2317  # runs from the EXIT trap set in lifecycle
restore() {
  local rc=$?
  timeout 90 "${COMPOSE_CMD[@]}" start "$NATS_SERVICE" "$CORE_SERVICE" >/dev/null 2>&1 || true
  timeout 90 "${COMPOSE_CMD[@]}" up -d --no-deps "$EDGE_SERVICE" >/dev/null 2>&1 || true
  # bash 3.2 (macOS) ends with 0 when an unset variable stops a script that has an EXIT trap.
  [[ $rc != 0 || -n "${FINISHED:-}" ]] || exit 1
}

# --- lifecycle ------------------------------------------------------------------------------

lifecycle() {
  local probe="${HEALTH_URL:-$EDGE_URL}" initial after ok_live=1 ok_live_public=1 ok_ready=1 ok_public=1 ready=0 ok_nats=1 _
  trap restore EXIT

  echo "== edge-lifecycle: EDGE_SERVICE=$EDGE_SERVICE CORE_SERVICE=$CORE_SERVICE NATS_SERVICE=$NATS_SERVICE"
  compose stop "$EDGE_SERVICE"
  compose stop "$CORE_SERVICE"
  compose up -d --no-deps "$EDGE_SERVICE"

  # Liveness comes up with core down (spec 01 R2).
  for _ in $(seq 1 30); do [[ "$(code_of "$probe/actuator/health/liveness")" == "200" ]] && break; sleep 1; done

  initial="$(container_state)"
  for _ in $(seq 1 "$HOLD_SECONDS"); do
    [[ "$(code_of "$probe/actuator/health/liveness")" == "200" ]] || ok_live=0
    # (review 2026-11-01, finding 6) the public listener's built-in liveness, before any table
    [[ "$(code_of "$EDGE_URL/actuator/health/liveness")" == "200" ]] || ok_live_public=0
    [[ "$(code_of "$probe/actuator/health/readiness")" == "503" ]] || ok_ready=0
    # Before ready, the public listener answers 503 (Startup, readiness and shutdown).
    [[ "$(code_of "$EDGE_URL/robots.txt")" == "503" ]] || ok_public=0
    sleep 1
  done
  after="$(container_state)"
  if ((ok_ready == 1 && ok_live == 1 && ok_live_public == 1 && ok_public == 1)) && [[ "$initial" == "$after" && "$after" == running* ]]; then
    pass "readiness stays 503 while core is down at start"
  else
    fail "readiness stays 503 while core is down at start" \
      "live=$ok_live live_public=$ok_live_public ready503=$ok_ready public503=$ok_public before='$initial' after='$after'"
  fi

  compose start "$CORE_SERVICE"
  for _ in $(seq 1 "$RECOVER_SECONDS"); do
    [[ "$(code_of "$probe/actuator/health/readiness")" == "200" ]] && { ready=1; break; }
    sleep 1
  done
  if ((ready == 1)) && [[ "$(code_of "$EDGE_URL/robots.txt")" == "200" ]]; then
    pass "ready once core is up"
  else
    fail "ready once core is up" "not ready, or robots.txt not 200, ${RECOVER_SECONDS} s after core started"
    skip "readiness stays 200 when NATS goes down after start" "the edge did not become ready"
    return
  fi

  compose stop "$NATS_SERVICE"
  for _ in $(seq 1 "$HOLD_SECONDS"); do
    [[ "$(code_of "$probe/actuator/health/readiness")" == "200" ]] || ok_nats=0
    [[ "$(code_of "$EDGE_URL/robots.txt")" == "200" ]] || ok_nats=0
    sleep 1
  done
  compose start "$NATS_SERVICE"
  if ((ok_nats == 1)); then
    pass "readiness stays 200 when NATS goes down after start"
  else
    fail "readiness stays 200 when NATS goes down after start" "readiness or robots.txt answered something other than 200 (spec 01 R3)"
  fi
}

# --- PROXY ----------------------------------------------------------------------------------

proxy() {
  local direct live ready
  if [[ -z "$HEALTH_URL" ]]; then
    for case_name in "${PROXY_CASES[@]}"; do skip "$case_name" "set HEALTH_URL"; done
    return
  fi
  live="$(code_of "$HEALTH_URL/actuator/health/liveness")"
  ready="$(code_of "$HEALTH_URL/actuator/health/readiness")"

  # A plain request carries no PROXY header, and this host is not a trusted sender: the edge
  # closes the connection at once, so curl reports no HTTP status. A closed connection proves
  # nothing when the edge is not up, so the health listener must answer first.
  direct="$(code_of "$EDGE_URL/robots.txt")"
  if [[ "$live" != "200" ]]; then
    fail "a direct connection is refused when PROXY is required" "the health listener answered liveness $live: is the edge up?"
  elif [[ "$direct" == "000" ]]; then
    pass "a direct connection is refused when PROXY is required"
  else
    fail "a direct connection is refused when PROXY is required" "got HTTP $direct; is KN_EDGE_PROXY_PROTOCOL=required, and is this host outside edge.proxy-protocol.trusted-senders?"
  fi

  if [[ "$live" == "200" && "$ready" == "200" ]]; then
    pass "the health listener answers without PROXY"
  else
    fail "the health listener answers without PROXY" "liveness $live, readiness $ready"
  fi
}

if runs lifecycle; then lifecycle; else
  for case_name in "${LIFECYCLE_CASES[@]}"; do skip "$case_name" "CASES does not include lifecycle"; done
fi
if runs proxy; then proxy; else
  for case_name in "${PROXY_CASES[@]}"; do skip "$case_name" "CASES does not include proxy"; done
fi

FINISHED=1
exit $((FAILURES == 0 ? 0 : 1))
