#!/usr/bin/env bash
# P1.01 — graceful shutdown (spec: kn-dev/specs/p1/01-workspace-skeleton.md, R12, R13, C7, C8).
#
# Draft for kn-acceptance `platform/`. Status: not yet run.
#
# Sends SIGTERM to one compose service while a load generator is running, and checks:
#   - readiness stops answering 200 within 2 s                         (R13, both stacks)
#   - no accepted request is cut off mid-response                      (R12, both stacks)
#   - the process exits within the shutdown deadline + 5 s             (R12, both stacks)
#   - readiness answers 503, not connection refused, during the drain  (C7, new stack only)
#   - the exit code is 0                                               (C8, new stack only)
# The load generator stops when readiness first fails, the way a load balancer stops routing.
# The service is started again at the end, so later tests find the stack as it was.
#
# Environment:
#   SERVICE            required. Compose service to stop (today: kelta-worker; new: kn-core).
#   BASE_URL           required. The service's URL as seen from where this runs.
#   COMPOSE            compose command (default "docker compose").
#   LOAD_PATH          path the load generator requests (default /actuator/health/liveness).
#   LOAD_AUTH          optional "Authorization: Bearer …" header value for LOAD_PATH.
#   LOAD_WORKERS       concurrent load loops (default 8).
#   DEADLINE_SECONDS   the service's shutdown deadline (default 30).
#   DRAIN_SECONDS      the new stack's drain delay (default 5).
#   STACK              "today" (default) or "kn".
#
# Needs bash 4+, curl, jq, GNU date, docker compose v2.
set -euo pipefail
shopt -s inherit_errexit

SERVICE="${SERVICE:?set SERVICE to the compose service to stop}"
BASE_URL="${BASE_URL:?set BASE_URL to the service URL}"
COMPOSE="${COMPOSE:-docker compose}"
LOAD_PATH="${LOAD_PATH:-/actuator/health/liveness}"
LOAD_AUTH="${LOAD_AUTH:-}"
LOAD_WORKERS="${LOAD_WORKERS:-8}"
DEADLINE_SECONDS="${DEADLINE_SECONDS:-30}"
DRAIN_SECONDS="${DRAIN_SECONDS:-5}"
STACK="${STACK:-today}"

WORK="$(mktemp -d)"
FAILURES=0
trap 'rm -rf "$WORK"' EXIT

read -r -a COMPOSE_CMD <<<"$COMPOSE"

now_ms() { date +%s%3N; }
pass() { printf 'PASS  %s\n' "$1"; }
fail() { printf 'FAIL  %s: %s\n' "$1" "$2"; FAILURES=$((FAILURES + 1)); }
warn() { printf 'WARN  %s: %s\n' "$1" "$2"; }
skip() { printf 'SKIP  %s: %s\n' "$1" "$2"; }

# Prints the readiness HTTP status, or "000" when no HTTP answer came back.
readiness_code() {
  curl -s -o /dev/null -w '%{http_code}' -m 2 "$BASE_URL/actuator/health/readiness" || true
}

# Prints "<state> <exit code>" of the service's container.
container_state() {
  timeout 20 "${COMPOSE_CMD[@]}" ps -a --format json "$SERVICE" \
    | jq -rs 'flatten | .[0] | "\(.State) \(.ExitCode)"'
}

wait_ready() {
  local deadline=$(( $(date +%s) + $1 ))
  while (( $(date +%s) < deadline )); do
    [[ "$(readiness_code)" == "200" ]] && return 0
    sleep 1
  done
  return 1
}

load_loop() {
  local id="$1" out="$WORK/load-$1.txt" code rc
  local -a headers=()
  [[ -n "$LOAD_AUTH" ]] && headers=(-H "Authorization: $LOAD_AUTH")
  while [[ ! -e "$WORK/stop-load" ]]; do
    rc=0
    code="$(curl -s -o /dev/null -w '%{http_code}' -m 10 "${headers[@]}" "$BASE_URL$LOAD_PATH")" || rc=$?
    printf '%s %s %s\n' "$(now_ms)" "$rc" "$code" >>"$out"
  done
  : "$id"
}

echo "== shutdown-drain: SERVICE=$SERVICE STACK=$STACK"
wait_ready 180 || { fail "precondition" "readiness never answered 200"; exit 1; }

for i in $(seq 1 "$LOAD_WORKERS"); do
  load_loop "$i" &
done
sleep 2

t_term="$(now_ms)"
timeout 20 "${COMPOSE_CMD[@]}" kill -s SIGTERM "$SERVICE" >/dev/null

# Watch readiness until it fails, then stop the load (the load balancer reacting).
t_not_ready=""
saw_503_during_drain=0
while :; do
  code="$(readiness_code)"
  elapsed=$(( $(now_ms) - t_term ))
  if [[ "$code" != "200" ]]; then
    [[ -z "$t_not_ready" ]] && t_not_ready="$(now_ms)"
    if [[ "$code" == "503" ]] && (( elapsed < (DRAIN_SECONDS - 1) * 1000 )); then
      saw_503_during_drain=1
    fi
    touch "$WORK/stop-load"
  fi
  (( elapsed > (DRAIN_SECONDS + 1) * 1000 )) && [[ -n "$t_not_ready" ]] && break
  (( elapsed > 10000 )) && break
  sleep 0.2
done
touch "$WORK/stop-load"
wait

# Wait for the process to exit.
t_exit=""
exit_code=""
limit_ms=$(( (DEADLINE_SECONDS + 5) * 1000 ))
while (( $(now_ms) - t_term < limit_ms + 5000 )); do
  read -r state code <<<"$(container_state)"
  if [[ "$state" == "exited" ]]; then
    t_exit="$(now_ms)"
    exit_code="$code"
    break
  fi
  sleep 0.5
done

# --- readiness stops answering 200 within 2 s (R13)
if [[ -z "$t_not_ready" ]]; then
  fail "readiness stops answering 200 within 2 s" "readiness kept answering 200"
elif (( t_not_ready - t_term <= 2000 )); then
  pass "readiness stops answering 200 within 2 s ($(( t_not_ready - t_term )) ms)"
else
  fail "readiness stops answering 200 within 2 s" "took $(( t_not_ready - t_term )) ms"
fi

# --- accepted requests complete (R12)
# curl exit codes: 0 answered; 7 refused (never accepted, fine); 18 partial body, 28 timed out
# after connecting: cut off. 52 empty reply and 56 reset are cut-offs on the new stack, where the
# drain delay keeps accepting; on today's stack a reset can also come from the kernel's accept
# backlog when the listener closes, so they are only warnings there.
cut=0; reset=0; answered=0; refused=0
for f in "$WORK"/load-*.txt; do
  [[ -e "$f" ]] || continue
  while read -r _ rc _; do
    case "$rc" in
      0) answered=$((answered + 1)) ;;
      7) refused=$((refused + 1)) ;;
      18|28) cut=$((cut + 1)) ;;
      52|56) reset=$((reset + 1)) ;;
      *) cut=$((cut + 1)) ;;
    esac
  done <"$f"
done
echo "      load: answered=$answered refused=$refused reset=$reset cut=$cut"
if (( cut > 0 )); then
  fail "accepted requests complete" "$cut request(s) cut off after connecting"
elif (( reset > 0 )) && [[ "$STACK" == "kn" ]]; then
  fail "accepted requests complete" "$reset request(s) reset during the drain"
elif (( reset > 0 )); then
  warn "accepted requests complete" "$reset reset(s) at listener close (today's stack)"
  pass "accepted requests complete"
else
  pass "accepted requests complete"
fi

# --- process exits within the deadline (R12)
if [[ -z "$t_exit" ]]; then
  fail "process exits within the deadline" "still running after $(( limit_ms / 1000 )) s"
elif (( t_exit - t_term <= limit_ms )); then
  pass "process exits within the deadline ($(( t_exit - t_term )) ms, exit code $exit_code)"
else
  fail "process exits within the deadline" "took $(( t_exit - t_term )) ms"
fi

# --- new stack only: readiness answers 503 during the drain delay (C7), exit code 0 (C8)
if [[ "$STACK" == "kn" ]]; then
  if (( saw_503_during_drain == 1 )); then
    pass "readiness answers 503 during the drain delay"
  else
    fail "readiness answers 503 during the drain delay" "readiness was refused or not 503"
  fi
  if [[ "$exit_code" == "0" ]]; then
    pass "exit code is 0"
  else
    fail "exit code is 0" "got '$exit_code'"
  fi
else
  skip "readiness answers 503 during the drain delay" "new-stack only"
  skip "exit code is 0" "new-stack only (today's JVM exits 143; recorded above)"
fi

# Leave the stack as it was.
timeout 60 "${COMPOSE_CMD[@]}" start "$SERVICE" >/dev/null || true
wait_ready 180 || warn "restore" "$SERVICE did not become ready again"

(( FAILURES == 0 ))
