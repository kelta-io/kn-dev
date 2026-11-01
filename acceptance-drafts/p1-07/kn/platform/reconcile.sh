#!/usr/bin/env bash
# P1.07 — the `reconcile-collection-tables` migrate step (spec: kn-dev/specs/p1/07-collections-fields.md,
# Reconcile contract; R24, R25, C21).
#
# Draft for kn-acceptance `kn/platform/` (Kelta Next suite), Kelta Next only. Status: not yet
# run; it can run once slices 07 and 08 have landed (README.md in this folder's parent).
#
# It defines one user collection through `POST /api/collections/_define` (curl + jq), damages
# its table as a superuser (like the P1.02 probes, it sources their lib.sh), runs migrate and
# reads the step's report lines. It repairs what it damaged and deletes the collection on exit.
# Run it only against a stack of its own: it makes migrate fail on purpose once.
#
# Cases:
#   a second migrate creates nothing                          R24, C21 (idempotent)
#   a missing column is recreated                             R25
#   an orphan is reported and kept                            C21
#   a type mismatch fails migrate                             C21
#   the report lines are well formed                          C21
#
# The report (spec Reconcile contract) is migrate's stdout, one JSON object per line; this step's
# lines carry "step": "reconcile-collection-tables". Logs go to stderr.
#
# Environment: lib.sh's connection variables (PROBE_PASSWORD is not needed), plus
#   API_BASE_URL      required. Tenant A's base URL up to, not including, "/api".
#   API_TOKEN         required. Bearer token of a tenant A admin.
#   MIGRATE_CMD       required. Runs one migrate to completion (`kn-migrate`, P1.02 README).
#   MIGRATE_TIMEOUT   optional. Seconds per migrate run (default 300).
#   CURL_TIMEOUT      optional. Seconds per HTTP call (default 30).
# shellcheck disable=SC2317  # cleanup helpers run indirectly, through on_exit
set -euo pipefail
shopt -s inherit_errexit
# In kn-acceptance this sits next to P1.02's lib.sh in kn/platform/.
# shellcheck source-path=SCRIPTDIR source=../../../p1-02/lib.sh
source "${KN_PLATFORM_LIB:-$(dirname "$0")/../../../p1-02/lib.sh}"
: "${API_BASE_URL:?set API_BASE_URL}" "${API_TOKEN:?set API_TOKEN}"
API_BASE_URL="${API_BASE_URL%/}"
MIGRATE_CMD="${MIGRATE_CMD:-}"
MIGRATE_TIMEOUT="${MIGRATE_TIMEOUT:-300}"
CURL_TIMEOUT="${CURL_TIMEOUT:-30}"
STEP="reconcile-collection-tables"
WORK="$(mktemp -d)"
remove_work() { rm -rf "$WORK"; }
on_exit remove_work

if [[ -z "$MIGRATE_CMD" ]]; then
  for c in "a second migrate creates nothing" "a missing column is recreated" "an orphan is reported and kept" \
    "a type mismatch fails migrate" "the report lines are well formed"; do
    skip "$c" "needs MIGRATE_CMD"
  done
  finish
fi

# api <method> <path> [json body]: the reply body goes to $WORK/reply.json; prints the status.
api() {
  local args=(-sS -m "$CURL_TIMEOUT" -o "$WORK/reply.json" -w '%{http_code}' -X "$1"
    -H "Authorization: Bearer $API_TOKEN" -H 'Accept: application/vnd.api+json')
  if [[ $# -ge 3 ]]; then
    args+=(-H 'Content-Type: application/vnd.api+json' --data "$3")
  fi
  curl "${args[@]}" "$API_BASE_URL$2"
}

# run_migrate <run>: runs MIGRATE_CMD once, its stdout to $WORK/<run>.out and its stderr to
# $WORK/<run>.err; prints its exit code (124 = timed out).
run_migrate() {
  local rc=0
  timeout "$MIGRATE_TIMEOUT" bash -c "$MIGRATE_CMD" >"$WORK/$1.out" 2>"$WORK/$1.err" || rc=$?
  echo "$rc"
}

# step_lines <run>: this step's report lines of a run, one compact JSON object per line.
step_lines() { jq -R -c --arg step "$STEP" 'fromjson? | select(type == "object" and .step == $step)' "$WORK/$1.out"; }

# summary_count <run> <action>: the step summary's count for an action ("missing" if none).
summary_count() {
  step_lines "$1" | jq -r --arg a "$2" 'select(.kind == "summary") | (.actions[$a] // "missing") | tostring' | tail -n 1
}

# item_for <run> <collection> <object> <action>: "yes" when the run has that item line.
item_for() {
  step_lines "$1" | jq -r --arg c "$2" --arg o "$3" --arg a "$4" \
    'select(.kind == "item" and .collection == $c and .object == $o and .action == $a) | "yes"' | head -n 1
}

require_stack

# --- fixture --------------------------------------------------------------------------------

status="$(api GET /api/tenants)"
[[ "$status" == 200 ]] || { fail "fixture" "GET /api/tenants answered $status"; finish; }
TENANT_ID="$(jq -r '.data[0].id' "$WORK/reply.json")"
SCHEMA="t_${TENANT_ID//-/}"
NAME="acc_p107_$(rand_hex 4)_r"
ORPHAN="acc_p107_$(rand_hex 4)_orphan"
COLLECTION_ID=""
cleanup() {
  admin_sql "DROP TABLE IF EXISTS \"$SCHEMA\".\"$ORPHAN\"" >/dev/null 2>&1 || true
  [[ -n "$COLLECTION_ID" ]] && api DELETE "/api/collections/$COLLECTION_ID?force=true" >/dev/null
}
on_exit cleanup

status="$(api POST /api/collections/_define "$(jq -n -c --arg name "$NAME" '{data: {type: "collection-definitions",
  attributes: {name: $name, displayName: "Reconcile", fields: [{name: "x", type: "STRING"}, {name: "n", type: "INTEGER"}]}}}')")"
[[ "$status" == 201 ]] || { fail "fixture" "_define answered $status: $(one_line "$(cat "$WORK/reply.json")")"; finish; }
COLLECTION_ID="$(jq -r '.data.id' "$WORK/reply.json")"
TABLE="\"$SCHEMA\".\"$NAME\""

column_type() {
  admin_sql "SELECT coalesce((SELECT format_type(atttypid, atttypmod) FROM pg_attribute
               WHERE attrelid = to_regclass($(sql_lit "$TABLE")) AND attname = $(sql_lit "$1") AND NOT attisdropped), 'none')"
}

# --- cases ----------------------------------------------------------------------------------

rc1="$(run_migrate first)"
rc2="$(run_migrate second)"
created="$(summary_count second CREATE)"
failed="$(summary_count second FAILED)"
if [[ "$rc1" == 0 && "$rc2" == 0 && "$created" == 0 && "$failed" == 0 ]]; then
  pass "a second migrate creates nothing"
else
  fail "a second migrate creates nothing" "exit $rc1 then $rc2; second summary CREATE=$created FAILED=$failed; stderr: $(one_line "$(tail -n 5 "$WORK/second.err")")"
fi

problems="$(step_lines second | jq -r '
  if .kind == "summary" then
    (if (.actions | type) != "object" or (.tenants | type) != "object" then "summary without actions or tenants" else empty end)
  elif .kind == "item" then
    (if ([.tenant, .object, .action] | all(type == "string")) | not then "item missing tenant, object or action"
     elif (.collection | type) != "string" and .action != "ORPHANED" then "item without collection"
     else empty end)
  else "unknown kind \(.kind)" end')"
summaries="$(step_lines second | jq -r 'select(.kind == "summary") | "s"' | wc -l)"
if [[ -z "$problems" && "$summaries" == 1 ]]; then
  pass "the report lines are well formed"
else
  fail "the report lines are well formed" "summaries=$summaries; $(one_line "$problems")"
fi

admin_sql "ALTER TABLE $TABLE DROP COLUMN x" >/dev/null
rc="$(run_migrate repair)"
if [[ "$rc" == 0 && "$(item_for repair "$NAME" "column x" CREATE)" == yes && "$(column_type x)" == text ]]; then
  pass "a missing column is recreated"
else
  fail "a missing column is recreated" "exit $rc; item: $(one_line "$(step_lines repair)"); column type now $(column_type x)"
fi

admin_sql "CREATE TABLE \"$SCHEMA\".\"$ORPHAN\" (id uuid)" >/dev/null
admin_sql "ALTER TABLE $TABLE ADD COLUMN acc_orphan_col text" >/dev/null
rc="$(run_migrate orphan)"
kept="$(admin_sql "SELECT (to_regclass($(sql_lit "\"$SCHEMA\".\"$ORPHAN\"")) IS NOT NULL)::text")/$(column_type acc_orphan_col)"
if [[ "$rc" == 0 && "$(item_for orphan "$NAME" "column acc_orphan_col" ORPHANED)" == yes \
  && -n "$(step_lines orphan | jq -r --arg t "$ORPHAN" 'select(.kind == "item" and .action == "ORPHANED" and (.object | endswith($t))) | "yes"')" \
  && "$kept" == "true/text" ]]; then
  pass "an orphan is reported and kept"
else
  fail "an orphan is reported and kept" "exit $rc; kept=$kept; lines: $(one_line "$(step_lines orphan)")"
fi
admin_sql "ALTER TABLE $TABLE DROP COLUMN acc_orphan_col" >/dev/null
admin_sql "DROP TABLE \"$SCHEMA\".\"$ORPHAN\"" >/dev/null

admin_sql "ALTER TABLE $TABLE ALTER COLUMN n TYPE text USING n::text" >/dev/null
rc="$(run_migrate mismatch)"
mismatch_item="$(item_for mismatch "$NAME" "column n" FAILED)"
type_after="$(column_type n)"
admin_sql "ALTER TABLE $TABLE ALTER COLUMN n TYPE integer USING n::integer" >/dev/null
rc_after="$(run_migrate restored)"
if [[ "$rc" != 0 && "$mismatch_item" == yes && "$type_after" == text && "$rc_after" == 0 ]]; then
  pass "a type mismatch fails migrate" "and the tenant's table was left as found"
else
  fail "a type mismatch fails migrate" "exit $rc (want non-zero), item=$mismatch_item, type after=$type_after, exit after restore=$rc_after"
fi

finish
