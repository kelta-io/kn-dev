#!/usr/bin/env bash
# P1.03 — configuration changes reach every replica (spec: kn-dev/specs/p1/03-kernel-metadata.md,
# R25, R26, R27, C16; spec 05 R22).
#
# Draft for kn-acceptance `kn/platform/` (Kelta Next suite), Kelta Next only. Status: not yet
# run; needs slices 05, 07 and 08 and two replicas (README.md in this folder's parent).
#
# Black-box over HTTP: it writes through one replica's API and reads through the others'. It
# never reads NATS: the `kn.config.*` subjects are internal (spec 03 C16), and spec 05's
# `config-events.spec.ts` covers the events themselves. It talks to each replica's own public
# listener, not through a load balancer, so it knows which replica served each request, and it
# sends the same `Authorization: Bearer` token a client sends through the edge: there is no
# replica-private header (spec 03 §6). In the all-in-one `kn` binary each replica serves the edge
# routes itself; in the split topology the URLs name `kn-core` replicas.
#
# Pod A is the first URL of POD_URLS; pod B is each other URL.
#
# Cases:
#   a field added on pod A is used on pod B                      R25
#   a system record changed on pod A is fresh on pod B           R26
#   read-after-write on the writing pod                          R27
#   a field deleted on pod A is gone on pod B                    C16
#
# Environment:
#   POD_URLS                    required. Comma-separated base URLs of the replicas, up to, not
#                               including, "/api", for one tenant (for example
#                               http://<replica-1>:8080/<slug>,http://<replica-2>:8080/<slug>).
#                               At least two; with one, only the read-after-write case runs.
#   API_TOKEN                   required. Bearer token (access token or PAT) of that tenant's
#                               admin: the one a client uses through the edge.
#   BROADCAST_DEADLINE_SECONDS  optional. How long a change may take to reach every other
#                               replica (default 5; spec 05's budget is 1 s at p99).
#   READY_SECONDS               optional. How long a fixture may take to appear (default 30).
#   CURL_TIMEOUT                optional. Seconds per request (default 10).
#
# Needs bash 4.4+, curl, jq, GNU date. Prints one PASS, FAIL or SKIP line per case, then the
# detail. Exits non-zero only on FAIL. Removes its fixture collection on exit.
#
# No `set -e`: a request that fails is that case's FAIL, not the end of the script.
# shellcheck disable=SC2317  # the probe functions run indirectly, through the wait helpers and trap
set -uo pipefail

: "${POD_URLS:?set POD_URLS}" "${API_TOKEN:?set API_TOKEN}"
DEADLINE="${BROADCAST_DEADLINE_SECONDS:-5}"
READY_SECONDS="${READY_SECONDS:-30}"
CURL_TIMEOUT="${CURL_TIMEOUT:-10}"
FAILURES=0

pass() { if [[ -n "${2:-}" ]]; then printf 'PASS   %s (%s)\n' "$1" "$2"; else printf 'PASS   %s\n' "$1"; fi; }
fail() { printf 'FAIL   %s: %s\n' "$1" "$2"; FAILURES=$((FAILURES + 1)); }
skip() { printf 'SKIP   %s: %s\n' "$1" "$2"; }
finish() { exit $((FAILURES == 0 ? 0 : 1)); }

echo "== config-broadcast"

PODS=()
IFS=',' read -r -a PODS <<<"$POD_URLS"
for i in "${!PODS[@]}"; do
  PODS[i]="${PODS[i]//[[:space:]]/}"
  PODS[i]="${PODS[i]%/}"
done
POD_A="${PODS[0]}"
OTHERS=("${PODS[@]:1}")
HEADER_ARGS=(-H "Authorization: Bearer $API_TOKEN")
ONE_REPLICA="needs at least two replicas in POD_URLS"

now_ms() { date +%s%3N; }

# api <base> <method> <path> [json body]: prints "<status>\n<body>"; status 000 when the
# request itself failed.
api() {
  local base="$1" method="$2" path="$3" body="${4:-}" out
  local args=(-sS -m "$CURL_TIMEOUT" -X "$method" -w '\n%{http_code}' "${HEADER_ARGS[@]}"
              -H 'Accept: application/vnd.api+json')
  [[ -n "$body" ]] && args+=(-H 'Content-Type: application/vnd.api+json' --data "$body")
  out="$(curl "${args[@]}" "$base$path" 2>/dev/null)" || out=$'\n000'
  printf '%s\n%s' "${out##*$'\n'}" "${out%$'\n'*}"
}
status_of() { head -n1 <<<"$1"; }
body_of() { tail -n +2 <<<"$1"; }
brief() { body_of "$1" | head -c 300 | tr '\n' ' '; }

# until_true <seconds> <command...>: polls every 200 ms; returns 0 as soon as the command does.
# Prints how long it took, in ms, when it succeeds.
until_true() {
  local seconds="$1" start now
  shift
  start="$(now_ms)"
  while :; do
    if "$@"; then
      now="$(now_ms)"
      printf '%s' "$((now - start))"
      return 0
    fi
    now="$(now_ms)"
    ((now - start > seconds * 1000)) && return 1
    sleep 0.2
  done
}

# on_others <seconds> <check> [args...]: polls `<check> <replica> [args...]` on every replica
# but pod A, from one start time, until it holds on each. Prints the elapsed ms; on timeout
# prints the replicas that still miss and returns 1.
on_others() {
  local seconds="$1" check="$2" start now pod
  shift 2
  local pending=("${OTHERS[@]}") still=()
  start="$(now_ms)"
  while :; do
    still=()
    for pod in "${pending[@]}"; do
      "$check" "$pod" "$@" || still+=("$pod")
    done
    now="$(now_ms)"
    if ((${#still[@]} == 0)); then
      printf '%s' "$((now - start))"
      return 0
    fi
    if ((now - start > seconds * 1000)); then
      printf '%s' "${still[*]}"
      return 1
    fi
    pending=("${still[@]}")
    sleep 0.2
  done
}

NAME="acc_p103_bcast_$(date +%s)_$RANDOM"
COLLECTION_ID=""
cleanup() {
  if [[ -n "$COLLECTION_ID" ]]; then
    api "$POD_A" DELETE "/api/collections/$COLLECTION_ID?force=true" >/dev/null
  fi
  return 0
}
trap cleanup EXIT

# The schema's field names, one per line.
schema_fields() { # <base>
  local r
  r="$(api "$1" GET "/api/collections/$NAME/schema")"
  [[ "$(status_of "$r")" == 200 ]] && body_of "$r" | jq -r '(.fields // .data.fields // [])[] | .name'
}
# Both read the whole list first: `grep -q` in a pipeline can end jq with SIGPIPE, which
# pipefail would report as a failure.
schema_has_field() { # <base> <field>: the schema answers and lists the field
  local names
  names="$(schema_fields "$1")" || return 1
  grep -qx -- "$2" <<<"$names"
}
schema_lacks_field() { # <base> <field>: the schema answers and does not list the field
  local names
  names="$(schema_fields "$1")" || return 1
  ! grep -qx -- "$2" <<<"$names"
}
collection_visible() { [[ "$(status_of "$(api "$1" GET "/api/collections/$COLLECTION_ID")")" == 200 ]]; }
records_routable() { [[ "$(status_of "$(api "$1" GET "/api/$NAME?page%5Bsize%5D=1")")" == 200 ]]; }
display_name_is() { # <base> <expected>
  local r
  r="$(api "$1" GET "/api/collections/$COLLECTION_ID")"
  [[ "$(status_of "$r")" == 200 && "$(body_of "$r" | jq -r '.data.attributes.displayName')" == "$2" ]]
}
add_field() { # <base> <name>: prints the new field's id
  local r body
  body="$(jq -cn --arg c "$COLLECTION_ID" --arg n "$2" \
    '{data: {type: "fields", attributes: {collectionId: $c, name: $n, displayName: $n, type: "STRING"}}}')"
  r="$(api "$1" POST /api/fields "$body")"
  [[ "$(status_of "$r")" == 201 ]] && body_of "$r" | jq -r '.data.id'
}
record_keeps() { # <base> <field> <value>: a create on that replica stores and serves the field
  local r body
  body="$(jq -cn --arg t "$NAME" --arg f "$2" --arg v "$3" '{data: {type: $t, attributes: {($f): $v}}}')"
  r="$(api "$1" POST "/api/$NAME" "$body")"
  [[ "$(status_of "$r")" == 201 && "$(body_of "$r" | jq -r --arg f "$2" '.data.attributes[$f]')" == "$3" ]]
}

# Fixture: one user collection, created on pod A, routable on every replica.
r="$(api "$POD_A" POST /api/collections \
  "$(jq -cn --arg n "$NAME" '{data: {type: "collections", attributes: {name: $n, displayName: "v1", tenantScoped: true}}}')")"
if [[ "$(status_of "$r")" != 201 ]]; then
  fail "fixture" "create collection on pod A answered $(status_of "$r"): $(brief "$r")"
  finish
fi
COLLECTION_ID="$(body_of "$r" | jq -r '.data.id')"
if ! until_true "$READY_SECONDS" records_routable "$POD_A" >/dev/null \
   || ! on_others "$READY_SECONDS" collection_visible >/dev/null \
   || ! on_others "$READY_SECONDS" records_routable >/dev/null; then
  fail "fixture" "collection $NAME not readable and routable on every replica within ${READY_SECONDS}s"
  finish
fi

# R25 — a field added on pod A is used on pod B: B's schema lists it and B stores its value.
case_name="a field added on pod A is used on pod B"
if ((${#OTHERS[@]} == 0)); then
  skip "$case_name" "$ONE_REPLICA"
elif [[ -z "$(add_field "$POD_A" label)" ]]; then
  fail "$case_name" "field add on pod A failed"
elif ! took="$(on_others "$DEADLINE" schema_has_field label)"; then
  fail "$case_name" "the schema still lacks the field after ${DEADLINE}s on: $took"
else
  dropped=""
  for pod in "${OTHERS[@]}"; do
    record_keeps "$pod" label hello || dropped+="${dropped:+ }$pod"
  done
  if [[ -n "$dropped" ]]; then
    fail "$case_name" "the new field's value was dropped on create by: $dropped"
  else
    pass "$case_name" "every other replica's schema listed it after ${took} ms"
  fi
fi

# R26 — a system record changed on pod A is fresh on pod B. Each other replica reads it first,
# so a response cache there holds the old value.
case_name="a system record changed on pod A is fresh on pod B"
if ((${#OTHERS[@]} == 0)); then
  skip "$case_name" "$ONE_REPLICA"
else
  stale=""
  for pod in "${OTHERS[@]}"; do
    display_name_is "$pod" v1 || stale+="${stale:+ }$pod"
  done
  if [[ -n "$stale" ]]; then
    fail "$case_name" "displayName v1 not served before the change by: $stale"
  else
    r="$(api "$POD_A" PATCH "/api/collections/$COLLECTION_ID" \
      "$(jq -cn --arg id "$COLLECTION_ID" '{data: {type: "collections", id: $id, attributes: {displayName: "v2"}}}')")"
    if [[ "$(status_of "$r")" != 200 ]]; then
      fail "$case_name" "PATCH on pod A answered $(status_of "$r"): $(brief "$r")"
    elif took="$(on_others "$DEADLINE" display_name_is v2)"; then
      pass "$case_name" "after ${took} ms"
    else
      fail "$case_name" "the old displayName is still served after ${DEADLINE}s by: $took"
    fi
  fi
fi

# R27 — read-after-write on the writing pod: no wait at all.
case_name="read-after-write on the writing pod"
if [[ -z "$(add_field "$POD_A" extra)" ]]; then
  fail "$case_name" "field add on pod A failed"
elif ! schema_has_field "$POD_A" extra; then
  fail "$case_name" "pod A's schema lacks the field it just added"
elif ! record_keeps "$POD_A" extra now; then
  fail "$case_name" "pod A dropped the value of the field it just added"
else
  pass "$case_name"
fi

# C16 — a field deleted on pod A is gone on pod B (today a field delete publishes nothing,
# reference W/listener/FieldConfigEventPublisher.java:108-114).
case_name="a field deleted on pod A is gone on pod B"
if ((${#OTHERS[@]} == 0)); then
  skip "$case_name" "$ONE_REPLICA"
else
  field_id="$(add_field "$POD_A" doomed)"
  if [[ -z "$field_id" ]] || ! on_others "$READY_SECONDS" schema_has_field doomed >/dev/null; then
    fail "$case_name" "fixture field never reached every other replica"
  else
    d="$(api "$POD_A" DELETE "/api/fields/$field_id")"
    if [[ "$(status_of "$d")" != 2* ]]; then
      fail "$case_name" "DELETE on pod A answered $(status_of "$d"): $(brief "$d")"
    elif took="$(on_others "$DEADLINE" schema_lacks_field doomed)"; then
      pass "$case_name" "after ${took} ms"
    else
      fail "$case_name" "the deleted field is still served after ${DEADLINE}s by: $took"
    fi
  fi
fi

finish
