#!/usr/bin/env bash
# P1.04 — a settings change reaches every replica (spec: kn-dev/specs/p1/04-settings.md).
#
# Draft for kn-acceptance `platform/`. Status: not yet run. See README.md in this folder.
# Covers R8 and R9 on both stacks, and C10 and C16 (the propagation budget) on the new stack.
#
# Black-box over HTTP, but it talks to each replica of the API service directly, not through a
# load balancer, so it knows which replica served each read.
#
#   today  Writes a governor-limits override (`maxReports`) on the first replica and waits until
#          every other replica's cached limits show it (`kelta.config.feature.changed` eviction,
#          spec R8). Needs ALLOW_MUTATION=1 and a platform admin (MANAGE_TENANTS); restores the
#          tenant's raw override bag at the end.
#   kn     Writes a tenant value of `query.page-size.default` on the first replica and waits until
#          every other replica resolves it, then deletes it and waits again. Needs a tenant
#          admin with CUSTOMIZE_APPLICATION and VIEW_SETUP. Removes the value at the end.
#
# Environment:
#   POD_URLS          required. Comma-separated base URLs of at least two replicas, up to, not
#                     including, "/api" (for example http://<replica-1>:8080,http://<replica-2>:8080).
#   POD_HEADERS_FILE  required. A file of curl header lines ("Name: value", one per line) that
#                     authenticate the caller on a replica directly. Today: the gateway-forwarded
#                     headers the worker trusts, including X-User-Profile-Id. kn: an
#                     Authorization header.
#   TENANT_ID         required on today's stack. The tenant those headers act on.
#   BUDGET_MS         optional. Longest allowed time from write response to visibility on every
#                     replica (default 1000, spec latency budget).
#   ROUNDS            optional. Write-and-wait rounds (default 5). The slowest round counts.
#   ALLOW_MUTATION    "1" to run the today case (it changes and restores governor limits).
#   STACK             "today" (default) or "kn".
#   CURL_TIMEOUT      optional. Seconds per request (default 10).
#
# Needs bash 4.4+, curl, jq, GNU date. Prints one PASS, FAIL, WARN or SKIP line per case. Exits
# non-zero only on FAIL.
set -uo pipefail

: "${POD_URLS:?set POD_URLS}" "${POD_HEADERS_FILE:?set POD_HEADERS_FILE}"
BUDGET_MS="${BUDGET_MS:-1000}"
ROUNDS="${ROUNDS:-5}"
STACK="${STACK:-today}"
CURL_TIMEOUT="${CURL_TIMEOUT:-10}"
FAILURES=0

pass() { printf 'PASS   %s\n' "$1"; }
fail() { printf 'FAIL   %s: %s\n' "$1" "$2"; FAILURES=$((FAILURES + 1)); }
warn() { printf 'WARN   %s: %s\n' "$1" "$2"; }
skip() { printf 'SKIP   %s: %s\n' "$1" "$2"; }
finish() { exit $(( FAILURES == 0 ? 0 : 1 )); }

IFS=',' read -r -a PODS <<<"$POD_URLS"
for i in "${!PODS[@]}"; do PODS[$i]="${PODS[$i]%/}"; done
if (( ${#PODS[@]} < 2 )); then
  warn "replicas" "POD_URLS names ${#PODS[@]} replica; cross-replica cases need at least 2"
fi

HEADER_ARGS=()
while IFS= read -r line; do
  [[ -n "$line" ]] && HEADER_ARGS+=(-H "$line")
done < "$POD_HEADERS_FILE"

now_ms() { date +%s%3N; }

# api <base> <method> <path> [body] [media] → prints "<status>\n<body>"
api() {
  local base="$1" method="$2" path="$3" body="${4:-}" media="${5:-application/vnd.api+json}"
  local args=(-sS -m "$CURL_TIMEOUT" -X "$method" -w '\n%{http_code}' "${HEADER_ARGS[@]}"
              -H "Accept: $media, application/json")
  [[ -n "$body" ]] && args+=(-H "Content-Type: $media" --data "$body")
  local out; out="$(curl "${args[@]}" "$base$path" 2>/dev/null)" || out=$'\n000'
  printf '%s\n%s' "${out##*$'\n'}" "${out%$'\n'*}"
}
status_of() { head -n1 <<<"$1"; }
body_of()   { tail -n +2 <<<"$1"; }

# wait_all <deadline ms> <check function> <expected>: polls every other replica until each one
# passes; prints the elapsed ms of the slowest; returns 1 on timeout.
wait_all() {
  local deadline_ms="$1" check="$2" expected="$3" start; start="$(now_ms)"
  local pending=("${PODS[@]:1}")
  while (( ${#pending[@]} > 0 )); do
    local still=()
    for pod in "${pending[@]}"; do "$check" "$pod" "$expected" || still+=("$pod"); done
    pending=("${still[@]}")
    (( ${#pending[@]} == 0 )) && break
    (( $(now_ms) - start > deadline_ms )) && { printf '%s' "$(( $(now_ms) - start ))"; return 1; }
    sleep 0.05
  done
  printf '%s' "$(( $(now_ms) - start ))"
}

# ------------------------------------------------------------------------------------------------
# Today: governor-limits override, evicted on every worker by kelta.config.feature.changed.
# ------------------------------------------------------------------------------------------------
today_reports() { # <pod> <expected> → 0 when the pod's merged limits show maxReports = expected
  local r; r="$(api "$1" GET /api/governor-limits '' application/json)"
  [[ "$(status_of "$r")" == 200 ]] && body_of "$r" | jq -e --argjson v "$2" '.data.attributes.limits.maxReports == $v' >/dev/null
}

run_today() {
  : "${TENANT_ID:?set TENANT_ID on today's stack}"
  if [[ "${ALLOW_MUTATION:-}" != 1 ]]; then
    skip "every replica sees the write within the budget" "changes governor limits; set ALLOW_MUTATION=1"
    return
  fi
  local row; row="$(api "${PODS[0]}" GET "/api/tenants/$TENANT_ID")"
  if [[ "$(status_of "$row")" != 200 ]]; then
    fail "setup" "GET /api/tenants/$TENANT_ID answered $(status_of "$row")"; return
  fi
  local original; original="$(body_of "$row" | jq -c '.data.attributes.limits // {}')"
  restore_today() { api "${PODS[0]}" PUT /api/governor-limits "$original" application/json >/dev/null; }
  trap restore_today EXIT

  local worst=0 ok=1
  for (( round = 1; round <= ROUNDS; round++ )); do
    for pod in "${PODS[@]}"; do api "$pod" GET /api/governor-limits '' application/json >/dev/null; done # warm caches
    local value=$(( 7000 + RANDOM % 1000 ))
    local body; body="$(jq -c --argjson v "$value" '. + {maxReports: $v}' <<<"$original")"
    local w; w="$(api "${PODS[0]}" PUT /api/governor-limits "$body" application/json)"
    if [[ "$(status_of "$w")" != 200 ]]; then fail "every replica sees the write within the budget" "write answered $(status_of "$w")"; return; fi
    if ! body_of "$w" | jq -e --argjson v "$value" '.data.attributes.limits.maxReports == $v' >/dev/null; then
      fail "writes are visible on the writing replica at once" "the write response does not show maxReports=$value"; ok=0
    fi
    local ms; if ! ms="$(wait_all $(( BUDGET_MS * 10 )) today_reports "$value")"; then
      fail "every replica sees the write within the budget" "round $round: not visible after ${ms} ms"; ok=0; break
    fi
    (( ms > worst )) && worst="$ms"
  done
  (( ok )) && pass "writes are visible on the writing replica at once"
  if (( ok )); then
    if (( worst <= BUDGET_MS )); then pass "every replica sees the write within the budget (slowest ${worst} ms)"
    else fail "every replica sees the write within the budget" "slowest round ${worst} ms > ${BUDGET_MS} ms"; fi
  fi
  restore_today; trap - EXIT
}

# ------------------------------------------------------------------------------------------------
# kn: a tenant value of query.page-size.default.
# ------------------------------------------------------------------------------------------------
KEY="query.page-size.default"
kn_value_is() { # <pod> <expected JSON> → 0 when the pod's effective value equals expected
  local r; r="$(api "$1" GET "/api/admin/settings/$KEY")"
  [[ "$(status_of "$r")" == 200 ]] && body_of "$r" | jq -e --argjson v "$2" '.data.attributes.value == $v' >/dev/null
}

run_kn() {
  cleanup_kn() { api "${PODS[0]}" DELETE "/api/admin/settings/$KEY/tenant" >/dev/null; }
  trap cleanup_kn EXIT
  cleanup_kn
  local base; base="$(api "${PODS[0]}" GET "/api/admin/settings/$KEY")"
  if [[ "$(status_of "$base")" != 200 ]]; then fail "setup" "GET $KEY answered $(status_of "$base")"; return; fi
  local inherited; inherited="$(body_of "$base" | jq -c '.data.attributes.value')"

  local worst_write=0 worst_delete=0 ok=1
  for (( round = 1; round <= ROUNDS; round++ )); do
    for pod in "${PODS[@]}"; do api "$pod" GET "/api/admin/settings/$KEY" >/dev/null; done # warm caches
    local value=$(( 21 + RANDOM % 170 ))
    [[ "$value" == "$inherited" ]] && value=$(( value + 1 ))
    local w; w="$(api "${PODS[0]}" PUT "/api/admin/settings/$KEY/tenant" \
      "{\"data\":{\"type\":\"setting-values\",\"attributes\":{\"value\":$value}}}")"
    if [[ "$(status_of "$w")" != 200 ]]; then fail "every replica sees the write within the budget" "write answered $(status_of "$w")"; return; fi
    kn_value_is "${PODS[0]}" "$value" || { fail "writes are visible on the writing replica at once" "round $round"; ok=0; }
    local ms
    if ! ms="$(wait_all $(( BUDGET_MS * 10 )) kn_value_is "$value")"; then
      fail "every replica sees the write within the budget" "round $round: not visible after ${ms} ms"; ok=0; break
    fi
    (( ms > worst_write )) && worst_write="$ms"
    local d; d="$(api "${PODS[0]}" DELETE "/api/admin/settings/$KEY/tenant")"
    [[ "$(status_of "$d")" == 204 ]] || { fail "every replica sees the delete within the budget" "delete answered $(status_of "$d")"; ok=0; break; }
    if ! ms="$(wait_all $(( BUDGET_MS * 10 )) kn_value_is "$inherited")"; then
      fail "every replica sees the delete within the budget" "round $round: still $value after ${ms} ms"; ok=0; break
    fi
    (( ms > worst_delete )) && worst_delete="$ms"
  done
  (( ok )) || return
  pass "writes are visible on the writing replica at once"
  if (( worst_write <= BUDGET_MS )); then pass "every replica sees the write within the budget (slowest ${worst_write} ms)"
  else fail "every replica sees the write within the budget" "slowest round ${worst_write} ms > ${BUDGET_MS} ms"; fi
  if (( worst_delete <= BUDGET_MS )); then pass "every replica sees the delete within the budget (slowest ${worst_delete} ms)"
  else fail "every replica sees the delete within the budget" "slowest round ${worst_delete} ms > ${BUDGET_MS} ms"; fi
}

if [[ "$STACK" == kn ]]; then run_kn; else run_today; skip "every replica sees the delete within the budget" "new-stack only"; fi
finish
