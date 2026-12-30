#!/usr/bin/env bash
# P1.07 — the `reconcile-collection-tables` migrate step (spec: kn-dev/specs/p1/07-collections-fields.md,
# Reconcile contract; R24, R25, C21).
#
# Kelta Next only (spec §6). It defines its collection through the wizard
# API with a tenant admin's token through the edge, so it needs slices 06, 07, 08, 09a and 10:
# with KN_SLICES set and without one of them, every case prints SKIP "runs when 06 / 07 / 08 / 09a
# / 10 land". The Phase 1 gate (acceptance/gate/p1.yaml, kn-dev spec p1/12) runs it on both topologies;
# README.md in this folder has its status. kn-core's reconcile tests check the same
# rules in-process.
#
# It defines one user collection through `POST /api/collection-definitions` (curl + jq), damages
# its table as a superuser (like the other probes here, it sources lib.sh), runs migrate and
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
#   MIGRATE_CMD       required. Runs one migrate to completion, stdout and stderr apart (`-T`,
#                     no TTY; README.md → SQL probes). Without it every case skips.
#   MIGRATE_TIMEOUT   optional. Seconds per migrate run (default 300).
#   CURL_TIMEOUT      optional. Seconds per HTTP call (default 30).
#   KN_SLICES         optional. Comma-separated Phase 1 slices the stack has built (as in
#   KN_PHASE          ../api/support/tenancy.ts). Unset, or KN_PHASE 2 or later, means every slice.
#
# Needs bash 3.2+, psql 15+, curl, jq, Python 3.
# shellcheck disable=SC2317,SC2329  # cleanup helpers run indirectly, through on_exit
set -euo pipefail
# A failure inside `$(…)` stops the script. macOS's bash 3.2 has no inherit_errexit; its posix mode
# does the same, but allows no `<(…)` and keeps `VAR=x function`'s VAR after the call.
shopt -s inherit_errexit 2>/dev/null || set -o posix

CASES=(
  "a second migrate creates nothing"
  "the report lines are well formed"
  "a missing column is recreated"
  "an orphan is reported and kept"
  "a type mismatch fails migrate"
)

# The slice gate (../api/support/tenancy.ts `slicesBuilt`): "7" and "07" name the same slice. It
# runs before lib.sh, which needs the database variables.
NEEDED_SLICES=(06 07 08 09a 10)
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
      for case_name in "${CASES[@]}"; do
        printf 'SKIP   %s: %s\n' "$case_name" "runs when 06 / 07 / 08 / 09a / 10 land (KN_SLICES=$KN_SLICES)"
      done
      exit 0
    fi
  done
fi

# shellcheck source-path=SCRIPTDIR source=lib.sh
source "${KN_PLATFORM_LIB:-$(dirname "$0")/lib.sh}"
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
  for case_name in "${CASES[@]}"; do skip "$case_name" "needs MIGRATE_CMD"; done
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
TENANT_WIRE_ID="$(jq -er '.data[0].id' "$WORK/reply.json")"
TENANT_ID="$(stored_wire_id tnt "$TENANT_WIRE_ID")"
SCHEMA="$(admin_sql "SELECT data_schema FROM tenant WHERE id = $(sql_lit "$TENANT_ID")")"
[[ "$SCHEMA" =~ ^t_[a-z0-9_]+$ ]] || { fail "fixture" "invalid tenant data schema"; finish; }
NAME="acc_p107_$(rand_hex 4)_r"
ORPHAN="acc_p107_$(rand_hex 4)_orphan"
COLLECTION_ID=""
cleanup() {
  admin_sql "DROP TABLE IF EXISTS \"$SCHEMA\".\"$ORPHAN\"" >/dev/null 2>&1 || true
  [[ -n "$COLLECTION_ID" ]] && api DELETE "/api/collections/$COLLECTION_ID?confirmDestructive=true" >/dev/null
}
on_exit cleanup

define_probe_collection COLLECTION_ID "$(jq -n -c --arg name "$NAME" '{name: $name,
  displayName: "Reconcile", fields: [{name: "x", type: "STRING"}, {name: "n", type: "INTEGER"}]}')" "fixture"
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

# Spec Reconcile contract, item 6. `collection` is absent on an orphaned table; a schema line
# belongs to the tenant, not to a collection, so it has none either.
problems="$(step_lines second | jq -r '
  def counts($want): type == "object" and (keys == ($want | sort)) and ([.[]] | all(type == "number"));
  if .kind == "summary" then
    (if (.actions | counts(["CREATE", "UPDATE", "ORPHANED", "FAILED"])) | not then "summary actions: \(.actions)"
     elif (.tenants | counts(["reconciled", "current", "failed"])) | not then "summary tenants: \(.tenants)"
     else empty end)
  elif .kind == "item" then
    (if ([.tenant, .object, .action] | all(type == "string")) | not then "item missing tenant, object or action: \(.)"
     elif (.object | test("^(schema|table|column|constraint|index|rls|policy) .")) | not then "item object kind: \(.object)"
     elif (.action | IN("CREATE", "UPDATE", "ORPHANED", "FAILED")) | not then "item action: \(.action)"
     elif (.collection | type) != "string"
          and (((.action == "ORPHANED" and (.object | startswith("table "))) or (.object | startswith("schema "))) | not)
       then "item without collection: \(.)"
     elif (has("detail") != (.action == "FAILED")) then "detail only on FAILED: \(.)"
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
