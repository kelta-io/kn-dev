#!/usr/bin/env bash
# P1.04 — a settings change reaches every replica (spec: kn-dev/specs/p1/04-settings.md, R8,
# R9, C10, C16).
#
# Kelta Next suite for kn-acceptance `kn/platform/`, Kelta Next only; no case is `@contract`
# (spec Q15). Status: not yet run. See README.md in this folder.
#
# Cases:
#   writes are visible on the writing replica at once                R9
#   every replica sees the write within the budget                   R8, C10, C16
#   every replica sees the delete within the budget                  C10
#
# Black-box over HTTP. The script writes a tenant value of `query.page-size.default` through the
# first replica's API and reads the effective value through every other replica's API until each
# one shows it; then it deletes the value and waits again. It talks to each replica directly, not
# through the edge, so it knows which replica served each read. It does not read NATS: the
# `ConfigChanged` subjects are internal (spec 05 C27), and the rule is that a write reaches every
# replica, however it travels. Each round first reads the setting on every replica, so each one
# holds the tenant's snapshot and the round measures invalidation, not a cold load. The slowest
# of ROUNDS rounds must stay within BUDGET_MS (spec §1 Latency budget, C16). The value is removed
# on exit.
#
# Environment:
#   POD_URLS          required. Comma-separated base URLs of the core replicas, up to, not
#                     including, "/api", each with tenant A's prefix as a replica expects it (for
#                     example http://<replica-1>:8080/<tenant A slug>,http://<replica-2>:8080/<slug>).
#                     At least two; with one, only the writing-replica case runs.
#   ADMIN_TOKEN       Bearer token of a tenant A admin with VIEW_SETUP and CUSTOMIZE_APPLICATION.
#   POD_HEADERS_FILE  optional, instead of ADMIN_TOKEN. A file of curl header lines ("Name: value",
#                     one per line) that authenticate that admin on a replica directly, for when a
#                     replica wants more than a bearer token.
#   BUDGET_MS         optional. Longest allowed time from the write's answer to visibility on
#                     every replica (default 1000, spec latency budget).
#   ROUNDS            optional. Write-and-wait rounds (default 5). The slowest round counts.
#   CURL_TIMEOUT      optional. Seconds per request (default 10).
#
# Output: one PASS, FAIL or SKIP line per case, then the detail. Exits non-zero only when a case
# failed; a run that stops before its verdict prints one FAIL line saying so.
#
# Needs bash 4.4+, curl, jq, GNU date.
set -euo pipefail
shopt -s inherit_errexit

FAILURES=0
pass() { if [[ -n "${2:-}" ]]; then printf 'PASS   %s (%s)\n' "$1" "$2"; else printf 'PASS   %s\n' "$1"; fi; }
fail() { printf 'FAIL   %s: %s\n' "$1" "$2"; FAILURES=$((FAILURES + 1)); }
skip() { printf 'SKIP   %s: %s\n' "$1" "$2"; }
finish() { exit $((FAILURES == 0 ? 0 : 1)); }

KEY="query.page-size.default"
VALUE_PATH="/api/admin/settings/$KEY"
TENANT_PATH="$VALUE_PATH/tenant"
CASE_LOCAL="writes are visible on the writing replica at once"
CASE_WRITE="every replica sees the write within the budget"
CASE_DELETE="every replica sees the delete within the budget"

: "${POD_URLS:?set POD_URLS}"
BUDGET_MS="${BUDGET_MS:-1000}"
ROUNDS="${ROUNDS:-5}"
CURL_TIMEOUT="${CURL_TIMEOUT:-10}"

PODS=()
IFS=',' read -r -a PODS <<<"$POD_URLS"
for i in "${!PODS[@]}"; do PODS[i]="${PODS[i]%/}"; done
WRITER="${PODS[0]}"

HEADER_ARGS=()
if [[ -n "${POD_HEADERS_FILE:-}" ]]; then
  while IFS= read -r line || [[ -n "$line" ]]; do
    if [[ -n "$line" ]]; then HEADER_ARGS+=(-H "$line"); fi
  done <"$POD_HEADERS_FILE"
else
  : "${ADMIN_TOKEN:?set ADMIN_TOKEN or POD_HEADERS_FILE}"
  HEADER_ARGS+=(-H "Authorization: Bearer $ADMIN_TOKEN")
fi

now_ms() { date +%s%3N; }

# api <base> <method> <path> [body]: prints "<status>" on the first line, then the body.
# A request that fails prints status 000.
api() {
  local base="$1" method="$2" path="$3" body="${4:-}" out
  local args=(-sS -m "$CURL_TIMEOUT" -X "$method" -w '\n%{http_code}' "${HEADER_ARGS[@]}"
    -H "Accept: application/vnd.api+json, application/json")
  if [[ -n "$body" ]]; then args+=(-H "Content-Type: application/vnd.api+json" --data "$body"); fi
  out="$(curl "${args[@]}" "$base$path" 2>/dev/null)" || out=$'\n000'
  printf '%s\n%s' "${out##*$'\n'}" "${out%$'\n'*}"
}
status_of() { head -n1 <<<"$1"; }
body_of() { tail -n +2 <<<"$1"; }

# value_is <pod> <JSON>: 0 when the pod's effective value of KEY equals the JSON.
value_is() {
  local r
  r="$(api "$1" GET "$VALUE_PATH")"
  [[ "$(status_of "$r")" == 200 ]] || return 1
  body_of "$r" | jq -e --argjson v "$2" '.data.attributes.value == $v' >/dev/null 2>&1
}

# wait_others <deadline ms> <JSON>: polls every replica but the writer until each shows the
# JSON. Prints the elapsed ms; returns 1 if the deadline passed first.
wait_others() {
  local deadline_ms="$1" expected="$2" start pod
  local pending=("${PODS[@]:1}") still=()
  start="$(now_ms)"
  while ((${#pending[@]} > 0)); do
    still=()
    for pod in "${pending[@]}"; do
      if ! value_is "$pod" "$expected"; then still+=("$pod"); fi
    done
    pending=("${still[@]}")
    if ((${#pending[@]} == 0)); then break; fi
    if (($(now_ms) - start > deadline_ms)); then
      printf '%s ms, still old on %s' "$(($(now_ms) - start))" "${pending[*]}"
      return 1
    fi
    sleep 0.05
  done
  printf '%s' "$(($(now_ms) - start))"
}

cleanup() { api "$WRITER" DELETE "$TENANT_PATH" >/dev/null 2>&1 || true; }
# shellcheck disable=SC2317  # runs from the EXIT trap below
on_exit() {
  local rc=$?
  cleanup
  if ((rc != 0 && FAILURES == 0)); then
    printf 'FAIL   %s: stopped with exit %s before a verdict (see the error above)\n' "${0##*/}" "$rc"
  fi
}
trap on_exit EXIT

echo "== settings-propagation"

for tool in curl jq; do
  if ! command -v "$tool" >/dev/null; then
    fail "setup" "needs $tool on PATH"
    finish
  fi
done

# --- setup: every replica serves the setting, and no tenant value is left from an earlier run
cleanup
for pod in "${PODS[@]}"; do
  r="$(api "$pod" GET "$VALUE_PATH")"
  if [[ "$(status_of "$r")" != 200 ]]; then
    fail "setup" "GET $VALUE_PATH on $pod answered $(status_of "$r"): $(body_of "$r" | head -c 300)"
    finish
  fi
done
inherited="$(body_of "$(api "$WRITER" GET "$VALUE_PATH")" | jq -c '.data.attributes.value')"
if ! [[ "$inherited" =~ ^[0-9]+$ ]]; then
  fail "setup" "the inherited value of $KEY is '$inherited', want an integer"
  finish
fi

local_ok=1
local_detail=""
worst_write=0
worst_delete=0
write_failed=""
delete_failed=""
previous="$inherited"

for ((round = 1; round <= ROUNDS; round++)); do
  for pod in "${PODS[@]}"; do api "$pod" GET "$VALUE_PATH" >/dev/null; done
  value=$((21 + RANDOM % 170))
  while [[ "$value" == "$inherited" || "$value" == "$previous" ]]; do value=$((21 + RANDOM % 170)); done
  previous="$value"

  # Write on the writer. The answer, and an immediate read on the same replica, show the value (R9).
  w="$(api "$WRITER" PUT "$TENANT_PATH" "{\"data\":{\"type\":\"setting-values\",\"attributes\":{\"value\":$value}}}")"
  if [[ "$(status_of "$w")" != 200 ]]; then
    fail "setup" "round $round: PUT $TENANT_PATH answered $(status_of "$w"): $(body_of "$w" | head -c 300)"
    finish
  fi
  if ! body_of "$w" | jq -e --argjson v "$value" '.data.attributes.value == $v' >/dev/null 2>&1; then
    local_ok=0
    local_detail="round $round: the write answer does not show $value"
  elif ! value_is "$WRITER" "$value"; then
    local_ok=0
    local_detail="round $round: a read on the writer right after the write does not show $value"
  fi

  if ((${#PODS[@]} < 2)); then
    cleanup
    continue
  fi

  if ms="$(wait_others $((BUDGET_MS * 10)) "$value")"; then
    if ((ms > worst_write)); then worst_write="$ms"; fi
  else
    write_failed="round $round: not visible after $ms"
    break
  fi

  d="$(api "$WRITER" DELETE "$TENANT_PATH")"
  if [[ "$(status_of "$d")" != 204 ]]; then
    delete_failed="round $round: DELETE answered $(status_of "$d")"
    break
  fi
  if ms="$(wait_others $((BUDGET_MS * 10)) "$inherited")"; then
    if ((ms > worst_delete)); then worst_delete="$ms"; fi
  else
    delete_failed="round $round: still $value after $ms"
    break
  fi
done

if ((local_ok)); then pass "$CASE_LOCAL" "every round of $ROUNDS"; else fail "$CASE_LOCAL" "$local_detail"; fi

if ((${#PODS[@]} < 2)); then
  skip "$CASE_WRITE" "POD_URLS names one replica; this case needs at least 2"
  skip "$CASE_DELETE" "POD_URLS names one replica; this case needs at least 2"
  finish
fi

if [[ -n "$write_failed" ]]; then
  fail "$CASE_WRITE" "$write_failed"
  skip "$CASE_DELETE" "the write did not reach every replica"
  finish
fi
if ((worst_write <= BUDGET_MS)); then
  pass "$CASE_WRITE" "slowest ${worst_write} ms over ${#PODS[@]} replicas, budget ${BUDGET_MS} ms"
else
  fail "$CASE_WRITE" "slowest round ${worst_write} ms > ${BUDGET_MS} ms"
fi

if [[ -n "$delete_failed" ]]; then
  fail "$CASE_DELETE" "$delete_failed"
elif ((worst_delete <= BUDGET_MS)); then
  pass "$CASE_DELETE" "slowest ${worst_delete} ms over ${#PODS[@]} replicas, budget ${BUDGET_MS} ms"
else
  fail "$CASE_DELETE" "slowest round ${worst_delete} ms > ${BUDGET_MS} ms"
fi

finish
