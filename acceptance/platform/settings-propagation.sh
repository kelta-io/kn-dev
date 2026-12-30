#!/usr/bin/env bash
# P1.04 — a settings change reaches every replica (spec: kn-dev/specs/p1/04-settings.md, R8,
# R9, C10, C16).
#
# Kelta Next only (spec Q15). The settings routes are slice 04's, mounted
# by slice 06, and callers sign in through 09a and 10: with KN_SLICES set and without 04, 06, 08,
# 09a or 10, every case prints SKIP "runs when … land". The Phase 1 gate (acceptance/gate/p1.yaml, kn-dev
# spec p1/12) runs it on the all-in-one topology only (below), on two kn replicas; README.md in
# this folder has its status. kn-core's `settings::it::two_instances_see_write_within_budget`
# checks the same budget across two core processes.
#
# Cases:
#   writes are visible on the writing replica at once                R9
#   every replica sees the write within the budget                   R8, C10, C16
#   every replica sees the delete within the budget                  C10
#
# Black-box over HTTP. The script writes a tenant value of `query.page-size.default` through the
# first replica's API and reads the effective value through every other replica's API until each
# one shows it; then it deletes the value and waits again. It talks to each replica's own public
# listener, not through a load balancer, so it knows which replica served each read, and it sends
# the same `Authorization: Bearer` token a client sends through the edge: there is no
# replica-private header and no back door (spec 03 §6, spec 04 §6).
#
# All-in-one only (kn-dev spec p1/12, X1): the URLs name replicas of the all-in-one `kn`, each of
# which runs its own edge in front of its own core, so a client's token is accepted on each one.
# The split topology has no such URL: a kn-core replica accepts only the edge's signed
# Kn-Assertion and refuses a bearer token sent straight to it, and the one edge in front of the
# core replicas does not say which replica served a read. There, every gate case runs against two
# core replicas instead. It does not read NATS: the `ConfigChanged` subjects are internal (spec 05 C27), and
# the rule is that a write reaches every replica, however it travels. Each round first reads the
# setting on every replica, so each one holds the tenant's snapshot and the round measures
# invalidation, not a cold load. The slowest of ROUNDS rounds must stay within BUDGET_MS (spec §1
# Latency budget, C16). The value is removed on exit.
#
# Environment:
#   POD_URLS          required. Comma-separated base URLs of the all-in-one `kn` replicas' own
#                     public listeners, up to, not including, "/api", each with tenant A's slug
#                     (for example http://<kn replica 1>:8080/<tenant A slug>,http://<kn replica
#                     2>:8080/<slug>). At least two; with one, only the writing-replica case runs.
#   API_TOKEN         required. Bearer token (access token or PAT) of a tenant A admin with
#                     VIEW_SETUP and CUSTOMIZE_APPLICATION: the one a client uses through the edge.
#   BUDGET_MS         optional. Longest allowed time from the write's answer to visibility on
#                     every replica (default 1000, spec latency budget).
#   ROUNDS            optional. Write-and-wait rounds (default 5). The slowest round counts.
#   CURL_TIMEOUT      optional. Seconds per request (default 10).
#   SETTLE_SECONDS    optional. How long setup waits out a replica answering 503 (default 30).
#   KN_SLICES         optional. Comma-separated Phase 1 slices the stack has built (as in
#   KN_PHASE          support/events.ts). Unset, or KN_PHASE 2 or later, means every slice.
#
# Output: one PASS, FAIL or SKIP line per case, then the detail. Exits non-zero only when a case
# failed; a run that stops before its verdict prints one FAIL line saying so.
#
# Needs bash 3.2+, curl, jq.
set -euo pipefail
# A failure inside `$(…)` stops the script. macOS's bash 3.2 has no inherit_errexit; its posix mode
# does the same, but allows no `<(…)` and keeps `VAR=x function`'s VAR after the call.
shopt -s inherit_errexit 2>/dev/null || set -o posix

FAILURES=0
pass() { if [[ -n "${2:-}" ]]; then printf 'PASS   %s (%s)\n' "$1" "$2"; else printf 'PASS   %s\n' "$1"; fi; }
fail() { printf 'FAIL   %s: %s\n' "$1" "$2"; FAILURES=$((FAILURES + 1)); }
skip() { printf 'SKIP   %s: %s\n' "$1" "$2"; }
finish() { FINISHED=1; exit $((FAILURES == 0 ? 0 : 1)); }

KEY="query.page-size.default"
VALUE_PATH="/api/admin/settings/$KEY"
# The stored tenant value is a `setting-values` resource (spec p2/40 → Settings).
VALUES_PATH="/api/admin/setting-values"
VALUES_QUERY="filter%5Bkey%5D=$KEY&filter%5Bscope%5D=tenant"
CASE_LOCAL="writes are visible on the writing replica at once"
CASE_WRITE="every replica sees the write within the budget"
CASE_DELETE="every replica sees the delete within the budget"

# The slice gate (support/events.ts `slicesBuilt`): "5" and "05" name the same slice.
NEEDED_SLICES=(04 06 08 09a 10)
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
      for case_name in "$CASE_LOCAL" "$CASE_WRITE" "$CASE_DELETE"; do
        skip "$case_name" "runs when 04 / 06 / 08 / 09a / 10 land (KN_SLICES=$KN_SLICES)"
      done
      exit 0
    fi
  done
fi

: "${POD_URLS:?set POD_URLS}" "${API_TOKEN:?set API_TOKEN}"
BUDGET_MS="${BUDGET_MS:-1000}"
ROUNDS="${ROUNDS:-5}"
CURL_TIMEOUT="${CURL_TIMEOUT:-10}"
SETTLE_SECONDS="${SETTLE_SECONDS:-30}"

PODS=()
IFS=',' read -r -a PODS <<<"$POD_URLS"
for i in "${!PODS[@]}"; do PODS[i]="${PODS[i]%/}"; done
WRITER="${PODS[0]}"

HEADER_ARGS=(-H "Authorization: Bearer $API_TOKEN")

now_ms() { jq -n 'now * 1000 | floor'; }

# api <base> <method> <path> [body]: prints "<status>" on the first line, then the body.
# A request that fails prints status 000.
api() {
  local base="$1" method="$2" path="$3" body="${4:-}" out
  local args=(-sS -m "$CURL_TIMEOUT" -X "$method" -w '\n%{http_code}' "${HEADER_ARGS[@]}"
    -H "Accept: application/vnd.api+json")
  if [[ -n "$body" ]]; then args+=(-H "Content-Type: application/vnd.api+json" --data "$body"); fi
  out="$(curl "${args[@]}" "$base$path" 2>/dev/null)" || out=$'\n000'
  printf '%s\n%s' "${out##*$'\n'}" "${out%$'\n'*}"
}
status_of() { head -n1 <<<"$1"; }
body_of() { tail -n +2 <<<"$1"; }

# settled_read <pod>: api's answer to reading KEY, once the pod stops answering 503. The probe
# before this one provisions a tenant, and an edge applying that tenant's config can answer a
# transient 503 (spec p1/10 → Principal), so a client waits that out. The budget applies to the
# rounds.
settled_read() {
  local deadline_ms r
  deadline_ms=$(($(now_ms) + SETTLE_SECONDS * 1000))
  while true; do
    r="$(api "$1" GET "$VALUE_PATH")"
    if [[ "$(status_of "$r")" != 503 ]] || (($(now_ms) >= deadline_ms)); then break; fi
    sleep 0.5
  done
  printf '%s' "$r"
}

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
    pending=(${still[@]+"${still[@]}"})
    if ((${#pending[@]} == 0)); then break; fi
    if (($(now_ms) - start > deadline_ms)); then
      printf '%s ms, still old on %s' "$(($(now_ms) - start))" "${pending[*]}"
      return 1
    fi
    sleep 0.05
  done
  printf '%s' "$(($(now_ms) - start))"
}

# value_id: the id of the writer's stored tenant value of KEY, or nothing.
value_id() {
  body_of "$(api "$WRITER" GET "$VALUES_PATH?$VALUES_QUERY")" \
    | jq -r --arg k "$KEY" '[.data[]? | select(.attributes.key == $k and .attributes.scope == "tenant")][0].id // empty' 2>/dev/null
}

# write_value <JSON>: PATCHes the stored tenant value, or POSTs one; prints api's answer.
write_value() {
  local id
  id="$(value_id)"
  if [[ -n "$id" ]]; then
    api "$WRITER" PATCH "$VALUES_PATH/$id" "{\"data\":{\"type\":\"setting-values\",\"id\":\"$id\",\"attributes\":{\"value\":$1}}}"
  else
    api "$WRITER" POST "$VALUES_PATH" \
      "{\"data\":{\"type\":\"setting-values\",\"attributes\":{\"key\":\"$KEY\",\"scope\":\"tenant\",\"value\":$1}}}"
  fi
}

# delete_value: DELETEs the stored tenant value; prints api's answer (status 204 when none is stored).
delete_value() {
  local id
  id="$(value_id)"
  if [[ -n "$id" ]]; then api "$WRITER" DELETE "$VALUES_PATH/$id"; else printf '204\n'; fi
}

cleanup() { delete_value >/dev/null 2>&1 || true; }
# shellcheck disable=SC2317  # runs from the EXIT trap below
on_exit() {
  local rc=$?
  # bash 3.2 (macOS) ends with 0 when an unset variable stops a script that has an EXIT trap.
  if ((rc == 0)) && [[ -z "${FINISHED:-}" ]]; then rc=1; fi
  cleanup
  if ((rc != 0 && FAILURES == 0)); then
    printf 'FAIL   %s: stopped with exit %s before a verdict (see the error above)\n' "${0##*/}" "$rc"
  fi
  exit "$rc"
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
for pod in "${PODS[@]}"; do
  r="$(settled_read "$pod")"
  if [[ "$(status_of "$r")" != 200 ]]; then
    hint=""
    if [[ "$(status_of "$r")" == 401 ]]; then
      hint=" (POD_URLS must name all-in-one kn replicas: a split kn-core replica refuses a bearer token)"
    fi
    fail "setup" "GET $VALUE_PATH on $pod answered $(status_of "$r")$hint: $(body_of "$r" | head -c 300)"
    finish
  fi
done
cleanup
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
  w="$(write_value "$value")"
  if [[ "$(status_of "$w")" != 200 && "$(status_of "$w")" != 201 ]]; then
    fail "setup" "round $round: the write to $VALUES_PATH answered $(status_of "$w"): $(body_of "$w" | head -c 300)"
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

  d="$(delete_value)"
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
