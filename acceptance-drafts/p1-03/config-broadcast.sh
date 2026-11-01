#!/usr/bin/env bash
# P1.03 — configuration changes reach every replica (spec: kn-dev/specs/p1/03-kernel-metadata.md).
#
# Draft for kn-acceptance `platform/`. Status: not yet run. See README.md in this folder.
# Covers R25, R26, R27 (should pass on both stacks) and C16 (the field-delete case: expected
# XFAIL on today's stack, PASS on kn).
#
# Black-box over HTTP, but it talks to two replicas of the API service directly, not through a
# load balancer, so it knows which replica served each request.
#
# Environment:
#   POD_A_URL, POD_B_URL        required. Base URLs of two replicas, up to, not including,
#                               "/api" (for example http://<replica-a-ip>:8080).
#   POD_HEADERS_FILE            required. A file of curl header lines ("Name: value", one per
#                               line) that authenticate a tenant admin on a replica directly.
#                               Today: the gateway-forwarded headers the worker trusts. kn: an
#                               Authorization header.
#   BROADCAST_DEADLINE_SECONDS  optional. How long a change may take to reach the other
#                               replica (default 5).
#   STACK                       "today" (default) or "kn".
#   CURL_TIMEOUT                optional. Seconds per request (default 10).
#
# Needs bash 4.4+, curl, jq. Prints one PASS, FAIL, XFAIL or SKIP line per case. Exits non-zero
# only on FAIL. Removes its fixture collection on exit.
set -uo pipefail

: "${POD_A_URL:?set POD_A_URL}" "${POD_B_URL:?set POD_B_URL}" "${POD_HEADERS_FILE:?set POD_HEADERS_FILE}"
DEADLINE="${BROADCAST_DEADLINE_SECONDS:-5}"
STACK="${STACK:-today}"
CURL_TIMEOUT="${CURL_TIMEOUT:-10}"
FAILURES=0

pass()  { printf 'PASS   %s\n' "$1"; }
fail()  { printf 'FAIL   %s: %s\n' "$1" "$2"; FAILURES=$((FAILURES + 1)); }
skip()  { printf 'SKIP   %s: %s\n' "$1" "$2"; }
xfail() { printf 'XFAIL  %s: %s\n' "$1" "$2"; }

HEADER_ARGS=()
while IFS= read -r line; do
  [[ -n "$line" ]] && HEADER_ARGS+=(-H "$line")
done < "$POD_HEADERS_FILE"

# api <base> <method> <path> [json body] → prints "<status>\n<body>"
api() {
  local base="$1" method="$2" path="$3" body="${4:-}"
  local args=(-sS -m "$CURL_TIMEOUT" -X "$method" -w '\n%{http_code}' "${HEADER_ARGS[@]}"
              -H 'Accept: application/vnd.api+json')
  [[ -n "$body" ]] && args+=(-H 'Content-Type: application/vnd.api+json' --data "$body")
  local out; out="$(curl "${args[@]}" "$base$path" 2>/dev/null)" || out=$'\n000'
  printf '%s\n%s' "${out##*$'\n'}" "${out%$'\n'*}"
}
status_of() { head -n1 <<<"$1"; }
body_of()   { tail -n +2 <<<"$1"; }

# until_true <seconds> <command...>: polls every 200 ms; returns 0 as soon as the command does.
until_true() {
  local end=$(( $(date +%s) + $1 )); shift
  while (( $(date +%s) <= end )); do
    "$@" && return 0
    sleep 0.2
  done
  return 1
}

NAME="acc_p103_bcast_$(date +%s)_$RANDOM"
COLLECTION_ID=""
cleanup() { [[ -n "$COLLECTION_ID" ]] && api "$POD_A_URL" DELETE "/api/collections/$COLLECTION_ID" >/dev/null; }
trap cleanup EXIT

schema_has_field() { # <base> <field>
  local r; r="$(api "$1" GET "/api/collections/$NAME/schema")"
  [[ "$(status_of "$r")" == 200 ]] && body_of "$r" | jq -e --arg f "$2" \
    '[(.fields // .data.fields // [])[] | .name] | index($f) != null' >/dev/null
}
schema_lacks_field() { # <base> <field>
  local r; r="$(api "$1" GET "/api/collections/$NAME/schema")"
  [[ "$(status_of "$r")" == 200 ]] && body_of "$r" | jq -e --arg f "$2" \
    '[(.fields // .data.fields // [])[] | .name] | index($f) == null' >/dev/null
}
collection_visible() { [[ "$(status_of "$(api "$1" GET "/api/collections/$COLLECTION_ID")")" == 200 ]]; }
display_name_is() { # <base> <expected>
  local r; r="$(api "$1" GET "/api/collections/$COLLECTION_ID")"
  [[ "$(status_of "$r")" == 200 ]] && [[ "$(body_of "$r" | jq -r '.data.attributes.displayName')" == "$2" ]]
}
add_field() { # <base> <name> → prints the field id
  local r; r="$(api "$1" POST "/api/collections/$COLLECTION_ID/fields" \
    "{\"data\":{\"type\":\"fields\",\"attributes\":{\"name\":\"$2\",\"displayName\":\"$2\",\"type\":\"string\"}}}")"
  [[ "$(status_of "$r")" == 201 ]] && body_of "$r" | jq -r '.data.id'
}
record_keeps() { # <base> <field> <value>
  local r; r="$(api "$1" POST "/api/$NAME" "{\"data\":{\"type\":\"$NAME\",\"attributes\":{\"$2\":\"$3\"}}}")"
  [[ "$(status_of "$r")" == 201 ]] && [[ "$(body_of "$r" | jq -r --arg f "$2" '.data.attributes[$f]')" == "$3" ]]
}

# Fixture: one user collection, created on A and visible on B.
r="$(api "$POD_A_URL" POST /api/collections \
  "{\"data\":{\"type\":\"collections\",\"attributes\":{\"name\":\"$NAME\",\"displayName\":\"v1\",\"active\":true}}}")"
if [[ "$(status_of "$r")" != 201 ]]; then
  fail "fixture" "create collection on A answered $(status_of "$r"): $(body_of "$r" | head -c 300)"
  exit 1
fi
COLLECTION_ID="$(body_of "$r" | jq -r '.data.id')"
until_true 30 collection_visible "$POD_B_URL" || { fail "fixture" "collection never visible on B"; exit 1; }

# R25 — a field added on pod A is used on pod B.
case_name="a field added on pod A is used on pod B"
if add_field "$POD_A_URL" label >/dev/null; then
  if ! until_true "$DEADLINE" schema_has_field "$POD_B_URL" label; then
    fail "$case_name" "B's schema lacks the field after ${DEADLINE}s"
  elif ! record_keeps "$POD_B_URL" label hello; then
    fail "$case_name" "B dropped the new field's value on create"
  else
    pass "$case_name"
  fi
else
  fail "$case_name" "field add on A failed"
fi

# R26 — a system record changed on pod A is fresh on pod B (B read it first, so it may be cached).
case_name="a system record changed on pod A is fresh on pod B"
display_name_is "$POD_B_URL" v1 >/dev/null
r="$(api "$POD_A_URL" PATCH "/api/collections/$COLLECTION_ID" \
  "{\"data\":{\"type\":\"collections\",\"id\":\"$COLLECTION_ID\",\"attributes\":{\"displayName\":\"v2\"}}}")"
if [[ "$(status_of "$r")" != 200 ]]; then
  fail "$case_name" "PATCH on A answered $(status_of "$r")"
elif until_true "$DEADLINE" display_name_is "$POD_B_URL" v2; then
  pass "$case_name"
else
  fail "$case_name" "B still serves the old displayName after ${DEADLINE}s"
fi

# R27 — read-after-write on the writing pod: no wait at all.
case_name="read-after-write on the writing pod"
if add_field "$POD_A_URL" extra >/dev/null; then
  if schema_has_field "$POD_A_URL" extra && record_keeps "$POD_A_URL" extra now; then
    pass "$case_name"
  else
    fail "$case_name" "A did not use the field it just added"
  fi
else
  fail "$case_name" "field add on A failed"
fi

# C16 — a field deleted on pod A is gone on pod B. Today a field delete publishes nothing
# (reference W/listener/FieldConfigEventPublisher.java:108-114), so B keeps serving it.
case_name="a field deleted on pod A is gone on pod B"
field_id="$(add_field "$POD_A_URL" doomed)"
if [[ -z "$field_id" ]] || ! until_true 30 schema_has_field "$POD_B_URL" doomed; then
  fail "$case_name" "fixture field never reached B"
else
  d="$(api "$POD_A_URL" DELETE "/api/fields/$field_id")"
  if [[ "$(status_of "$d")" != 2* ]]; then
    fail "$case_name" "DELETE on A answered $(status_of "$d")"
  elif until_true "$DEADLINE" schema_lacks_field "$POD_B_URL" doomed; then
    pass "$case_name"
  elif [[ "$STACK" == today ]]; then
    xfail "$case_name" "B still serves the deleted field after ${DEADLINE}s (spec C16)"
  else
    fail "$case_name" "B still serves the deleted field after ${DEADLINE}s"
  fi
fi

exit $(( FAILURES == 0 ? 0 : 1 ))
