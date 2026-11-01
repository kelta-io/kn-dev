#!/usr/bin/env bash
# P1.01 — startup refuses bad bootstrap config (spec: kn-dev/specs/p1/01-workspace-skeleton.md,
# R15, C1, C2).
#
# Draft for kn-acceptance `platform/`. Status: not yet run.
#
# Starts one-off containers of a service with a broken environment and checks that each refuses
# to start, names the variable, and never prints a secret value. The running stack is not
# touched: `compose run --no-deps` starts a separate container on the same network.
#
# Environment:
#   SERVICE       required. Compose service to start (today: kelta-worker; new: kn-core).
#   COMPOSE       compose command (default "docker compose").
#   RUN_TIMEOUT   seconds before a container that did not refuse is killed (default 120).
#   STACK         "today" (default) or "kn". "kn" adds the new-stack-only cases.
#
# Needs bash 4.4+, docker compose v2, base64, head.
set -euo pipefail
shopt -s inherit_errexit

SERVICE="${SERVICE:?set SERVICE to the compose service to start}"
COMPOSE="${COMPOSE:-docker compose}"
RUN_TIMEOUT="${RUN_TIMEOUT:-120}"
STACK="${STACK:-today}"

read -r -a COMPOSE_CMD <<<"$COMPOSE"
WORK="$(mktemp -d)"
FAILURES=0
NAMES=()
cleanup() {
  local name
  for name in "${NAMES[@]}"; do docker rm -f "$name" >/dev/null 2>&1 || true; done
  rm -rf "$WORK"
}
trap cleanup EXIT

pass() { printf 'PASS  %s\n' "$1"; }
fail() { printf 'FAIL  %s: %s\n' "$1" "$2"; FAILURES=$((FAILURES + 1)); }
skip() { printf 'SKIP  %s: %s\n' "$1" "$2"; }

# run_case <label> <env assignments…>: starts the service once with the given -e overrides.
# Sets RC (exit code; 124 = still running at RUN_TIMEOUT) and OUT (path of combined output).
run_case() {
  local label="$1"; shift
  local name="acc-bootstrap-$$-${#NAMES[@]}"
  local -a envs=()
  local kv
  for kv in "$@"; do envs+=(-e "$kv"); done
  NAMES+=("$name")
  OUT="$WORK/$label.log"
  RC=0
  timeout "$RUN_TIMEOUT" "${COMPOSE_CMD[@]}" run --rm --no-deps -T --name "$name" "${envs[@]}" "$SERVICE" \
    >"$OUT" 2>&1 || RC=$?
}

refused() { (( RC != 0 && RC != 124 && RC != 137 )); }

echo "== bootstrap-refusal: SERVICE=$SERVICE STACK=$STACK"

# --- R15: blank encryption key
run_case blank-key "KELTA_ENCRYPTION_KEY="
if ! refused; then
  fail "blank encryption key refuses start and names the variable" "exit code $RC"
elif ! grep -q 'KELTA_ENCRYPTION_KEY' "$OUT"; then
  fail "blank encryption key refuses start and names the variable" "output does not name KELTA_ENCRYPTION_KEY"
else
  pass "blank encryption key refuses start and names the variable (exit $RC)"
fi

# --- R15: well-formed Base64 of the wrong length (16 bytes); the value must not be printed
bad_key="$(head -c 16 /dev/urandom | base64)"
run_case short-key "KELTA_ENCRYPTION_KEY=$bad_key"
if ! refused; then
  fail "malformed key refuses start without printing it" "exit code $RC"
elif grep -qF -- "$bad_key" "$OUT"; then
  fail "malformed key refuses start without printing it" "the key value appears in the output"
else
  pass "malformed key refuses start without printing it (exit $RC)"
fi

if [[ "$STACK" != "kn" ]]; then
  for c in "malformed key error names the variable" "missing DATABASE_URL refuses start" \
           "every config error is reported in one run with exit 78" \
           "secret values are never printed" "unknown KN_ variable is an error"; do
    skip "$c" "new-stack only"
  done
  exit $(( FAILURES == 0 ? 0 : 1 ))
fi

# --- C1: the wrong-length error names the variable too
if grep -q 'KELTA_ENCRYPTION_KEY' "$WORK/short-key.log"; then
  pass "malformed key error names the variable"
else
  fail "malformed key error names the variable" "output does not name KELTA_ENCRYPTION_KEY"
fi

# --- C2: a required value has no default
run_case no-db "DATABASE_URL="
if (( RC == 78 )) && grep -q 'DATABASE_URL' "$OUT"; then
  pass "missing DATABASE_URL refuses start"
else
  fail "missing DATABASE_URL refuses start" "exit code $RC (want 78) or variable not named"
fi

# --- C1: all errors in one run, exit 78
run_case two-errors "DATABASE_URL=" "NATS_URL="
if (( RC == 78 )) && grep -q 'DATABASE_URL' "$OUT" && grep -q 'NATS_URL' "$OUT"; then
  pass "every config error is reported in one run with exit 78"
else
  fail "every config error is reported in one run with exit 78" "exit code $RC or a variable missing from the output"
fi

# --- C1: a secret next to a config error is never echoed
secret="acc-secret-$(head -c 9 /dev/urandom | base64 | tr -dc 'A-Za-z0-9')"
run_case secret "DATABASE_PASSWORD=$secret" "NATS_URL=not a url"
if (( RC == 78 )) && ! grep -qF -- "$secret" "$OUT"; then
  pass "secret values are never printed"
else
  fail "secret values are never printed" "exit code $RC (want 78) or the secret appears in the output"
fi

# --- C1: a typo in a KN_ variable is an error, not silence
run_case typo "KN_LOGG=debug"
if (( RC == 78 )) && grep -q 'KN_LOGG' "$OUT"; then
  pass "unknown KN_ variable is an error"
else
  fail "unknown KN_ variable is an error" "exit code $RC (want 78) or variable not named"
fi

(( FAILURES == 0 ))
