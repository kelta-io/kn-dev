#!/usr/bin/env bash
# P1.01 — readiness waits for startup work; a missing dependency delays readiness and never
# crashes the process (spec: kn-dev/specs/p1/01-workspace-skeleton.md, R11, C9, C10).
#
# Draft for kn-acceptance `platform/`. Status: not yet run. New-stack only: today's worker
# either crashes when its database is down at boot or becomes ready with an empty registry
# (spec 01 C9, C10), so this script skips unless STACK=kn.
#
# Steps: stop the service and Postgres; start the service alone; for HOLD_SECONDS check that
# liveness answers 200, readiness answers 503 and the container keeps running; start Postgres;
# readiness must answer 200 within RECOVER_SECONDS.
#
# Environment:
#   SERVICE           required. Compose service under test (kn-core, or kn for all-in-one).
#   BASE_URL          required. The service's URL as seen from where this runs.
#   DB_SERVICE        compose service of Postgres (default postgres).
#   COMPOSE           compose command (default "docker compose").
#   HOLD_SECONDS      how long the dependency stays down (default 20).
#   RECOVER_SECONDS   time allowed to become ready after Postgres returns (default 60).
#   STACK             "today" (default) or "kn".
#
# Needs bash 4.4+, curl, jq, docker compose v2.
set -euo pipefail
shopt -s inherit_errexit

SERVICE="${SERVICE:?set SERVICE}"
BASE_URL="${BASE_URL:?set BASE_URL}"
DB_SERVICE="${DB_SERVICE:-postgres}"
COMPOSE="${COMPOSE:-docker compose}"
HOLD_SECONDS="${HOLD_SECONDS:-20}"
RECOVER_SECONDS="${RECOVER_SECONDS:-60}"
STACK="${STACK:-today}"
read -r -a COMPOSE_CMD <<<"$COMPOSE"
FAILURES=0

pass() { printf 'PASS  %s\n' "$1"; }
fail() { printf 'FAIL  %s: %s\n' "$1" "$2"; FAILURES=$((FAILURES + 1)); }

if [[ "$STACK" != "kn" ]]; then
  printf 'SKIP  readiness-startup: new-stack only\n'
  exit 0
fi

code_of() { curl -s -o /dev/null -w '%{http_code}' -m 2 "$BASE_URL$1" || true; }
restarts() {
  local id
  id="$(timeout 20 "${COMPOSE_CMD[@]}" ps -q "$SERVICE")"
  [[ -n "$id" ]] || { echo "none"; return; }
  docker inspect -f '{{.State.Status}} {{.RestartCount}}' "$id"
}

restore() {
  timeout 60 "${COMPOSE_CMD[@]}" start "$DB_SERVICE" >/dev/null 2>&1 || true
  timeout 60 "${COMPOSE_CMD[@]}" up -d "$SERVICE" >/dev/null 2>&1 || true
}
trap restore EXIT

echo "== readiness-startup: SERVICE=$SERVICE DB_SERVICE=$DB_SERVICE"
timeout 60 "${COMPOSE_CMD[@]}" stop "$SERVICE" >/dev/null
timeout 60 "${COMPOSE_CMD[@]}" stop "$DB_SERVICE" >/dev/null
timeout 60 "${COMPOSE_CMD[@]}" up -d --no-deps "$SERVICE" >/dev/null

# Give the listener a moment to bind; liveness must come up even with Postgres down.
for _ in $(seq 1 30); do [[ "$(code_of /actuator/health/liveness)" == "200" ]] && break; sleep 1; done

initial="$(restarts)"
ok_live=1; ok_ready=1
for _ in $(seq 1 "$HOLD_SECONDS"); do
  [[ "$(code_of /actuator/health/liveness)" == "200" ]] || ok_live=0
  [[ "$(code_of /actuator/health/readiness)" == "503" ]] || ok_ready=0
  sleep 1
done
after="$(restarts)"

if (( ok_ready == 1 )); then
  pass "readiness stays 503 while Postgres is down"
else
  fail "readiness stays 503 while Postgres is down" "readiness answered something other than 503"
fi
if (( ok_live == 1 )) && [[ "$initial" == "$after" && "$after" == running* ]]; then
  pass "liveness stays 200 and the process keeps running"
else
  fail "liveness stays 200 and the process keeps running" "before='$initial' after='$after' live=$ok_live"
fi

timeout 60 "${COMPOSE_CMD[@]}" start "$DB_SERVICE" >/dev/null
ready=0
for _ in $(seq 1 "$RECOVER_SECONDS"); do
  [[ "$(code_of /actuator/health/readiness)" == "200" ]] && { ready=1; break; }
  sleep 1
done
if (( ready == 1 )); then
  pass "process keeps running and becomes ready when Postgres returns"
else
  fail "process keeps running and becomes ready when Postgres returns" "not ready after ${RECOVER_SECONDS} s"
fi

(( FAILURES == 0 ))
