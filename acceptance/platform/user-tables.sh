#!/usr/bin/env bash
# P1.07 — the shape of a user table in the database (spec: kn-dev/specs/p1/07-collections-fields.md,
# Storage contract; R14, R16, R17, C1, C3, C4, C5, C6, C17; reviewed 2026-11-01).
#
# Kelta Next only (spec §6). It defines its collections through the
# wizard API with a tenant admin's token through the edge, so it needs slices 06, 07, 08, 09a and
# 10: with KN_SLICES set and without one of them, every case prints SKIP "runs when 06 / 07 / 08
# / 09a / 10 land". The Phase 1 gate (acceptance/gate/p1.yaml, kn-dev spec p1/12) runs it on both
# topologies; README.md in this folder has its status. kn-core's storage tests check the
# same shape in-process.
#
# It defines two user collections through `POST /api/collection-definitions` (curl + jq), reads the
# catalog as a superuser like the other probes here (it sources lib.sh), and deletes both
# collections on exit. The table shape has no HTTP surface.
#
# Cases:
#   data schema is t_ and the tenant id                       C3
#   system columns and keys                                   C4
#   field columns have their storage type                     R14
#   field columns are nullable with no default                C5
#   column names are stored snake_case                        C6
#   every field row has its column                            C1
#   reference keys are composite with SET NULL or CASCADE     R16, R17
#   unique and reference indexes (and co_<t>)                 C17, ops/db-query-load B1
#   RLS is forced with one tenant_isolation policy            C4
#   owned by kn_platform, DML only for the app role           C4, Q4
#   the tenant id is pinned by a CHECK, not a foreign key     p2/12 R1, R2 (from slice p2/12)
#
# Slice p2/12 (kn-dev specs/p2/12-user-table-tenant-key.md) drops `fk_<t>_tenant` and adds
# `ck_<t>_tenant`. Once the stack has built it (KN_PHASE 3 or later; KN_PHASE 2 with KN_SLICES unset
# or listing p2/12), the reference case expects no tenant foreign key and the last case runs.
#
# Environment: lib.sh's connection variables (PROBE_PASSWORD is not needed), plus
#   API_BASE_URL      required. Tenant A's base URL up to, not including, "/api".
#   API_TOKEN         required. Bearer token of a tenant A admin.
#   APP_ROLE          required. The app role's name (the user in kn's DATABASE_URL).
#   CURL_TIMEOUT      optional. Seconds per HTTP call (default 30).
#   KN_SLICES         optional. Comma-separated Phase 1 slices the stack has built (as in
#   KN_PHASE          ../api/support/tenancy.ts). Unset, or KN_PHASE 2 or later, means every slice.
#
# Needs bash 4.4+, psql 15+, curl, jq, GNU coreutils.
# shellcheck disable=SC2317,SC2329  # cleanup helpers run indirectly, through on_exit
set -euo pipefail
shopt -s inherit_errexit

CASES=(
  "data schema is t_ and the tenant id"
  "system columns and keys"
  "field columns have their storage type"
  "field columns are nullable with no default"
  "column names are stored snake_case"
  "every field row has its column"
  "reference keys are composite with SET NULL or CASCADE"
  "unique and reference indexes"
  "RLS is forced with one tenant_isolation policy"
  "owned by kn_platform, DML only for the app role"
)

# Slice p2/12 built: the same rule as the suites' sliceBuilt (support/slices.ts).
p212_built() {
  local phase="${KN_PHASE:-1}"
  (( phase >= 3 )) && return 0
  (( phase == 2 )) || return 1
  [[ -z "${KN_SLICES:-}" ]] && return 0
  [[ ",${KN_SLICES// /}," == *",p2/12,"* || ",${KN_SLICES// /}," == *",p2-12,"* ]]
}
if p212_built; then
  CASES+=("the tenant id is pinned by a CHECK, not a foreign key")
fi

# The slice gate (../api/support/tenancy.ts `slicesBuilt`): "7" and "07" name the same slice. It
# runs before lib.sh, which needs the database variables.
NEEDED_SLICES=(06 07 08 09a 10)
slice_id() {
  local id="${1,,}"
  id="${id//[[:space:]]/}"
  if [[ "$id" =~ ^[0-9][a-z]?$ ]]; then id="0$id"; fi
  printf '%s' "$id"
}
if [[ -n "${KN_SLICES:-}" ]] && (( ${KN_PHASE:-1} < 2 )); then
  declare -A BUILT_SLICES=()
  IFS=',' read -r -a LISTED_SLICES <<<"$KN_SLICES"
  for listed in "${LISTED_SLICES[@]}"; do BUILT_SLICES["$(slice_id "$listed")"]=1; done
  for needed in "${NEEDED_SLICES[@]}"; do
    if [[ -z "${BUILT_SLICES[$needed]:-}" ]]; then
      for case_name in "${CASES[@]}"; do
        printf 'SKIP   %s: %s\n' "$case_name" "runs when 06 / 07 / 08 / 09a / 10 land (KN_SLICES=$KN_SLICES)"
      done
      exit 0
    fi
  done
fi

# shellcheck source-path=SCRIPTDIR source=lib.sh
source "${KN_PLATFORM_LIB:-$(dirname "$0")/lib.sh}"
: "${API_BASE_URL:?set API_BASE_URL}" "${API_TOKEN:?set API_TOKEN}" "${APP_ROLE:?set APP_ROLE}"
API_BASE_URL="${API_BASE_URL%/}"
CURL_TIMEOUT="${CURL_TIMEOUT:-30}"
WORK="$(mktemp -d)"
remove_work() { rm -rf "$WORK"; }
on_exit remove_work

# api <method> <path> [json body]: the reply body goes to $WORK/reply.json; prints the status.
api() {
  local args=(-sS -m "$CURL_TIMEOUT" -o "$WORK/reply.json" -w '%{http_code}' -X "$1"
    -H "Authorization: Bearer $API_TOKEN" -H 'Accept: application/vnd.api+json')
  if [[ $# -ge 3 ]]; then
    args+=(-H 'Content-Type: application/vnd.api+json' --data "$3")
  fi
  curl "${args[@]}" "$API_BASE_URL$2"
}

require_stack

# --- fixtures -------------------------------------------------------------------------------

TENANT="$(api GET /api/tenants)"
[[ "$TENANT" == 200 ]] || { fail "fixtures" "GET /api/tenants answered $TENANT"; finish; }
TENANT_ID="$(jq -r '.data[0].id' "$WORK/reply.json")"
SCHEMA="$(admin_sql "SELECT data_schema FROM tenant WHERE id = '$TENANT_ID'")"

SUFFIX="$(rand_hex 4)"
TARGET="acc_p107_${SUFFIX}_t"
MAIN="acc_p107_${SUFFIX}_m"
TARGET_ID=""
MAIN_ID=""
remove_collections() {
  [[ -n "$MAIN_ID" ]] && api DELETE "/api/collections/$MAIN_ID?confirmDestructive=true" >/dev/null
  [[ -n "$TARGET_ID" ]] && api DELETE "/api/collections/$TARGET_ID?confirmDestructive=true" >/dev/null
}
on_exit remove_collections

# define <var> <json attributes>: POST /api/collection-definitions; sets <var> to the new
# collection's id. It runs in this shell, not in a command substitution, so its FAIL line is
# printed and counted and `finish` ends the script.
define() {
  local status name
  status="$(api POST /api/collection-definitions "{\"data\":{\"type\":\"collection-definitions\",\"attributes\":$2}}")"
  # kn-core retries a create that met a busy authorization snapshot after its commit, and the retry
  # answers 400 `unique` for the name the first try created (gate 42808228438, all-in-one). The
  # names here are random, so that answer means this call created it: read it back.
  name="$(jq -r '.name' <<<"$2")"
  if [[ "$status" == 400 ]] && jq -e '.errors[0].code == "unique" and .errors[0].source.pointer == "/data/attributes/name"' \
      "$WORK/reply.json" >/dev/null 2>&1; then
    status="$(api GET "/api/collection-definitions/$name")"
    [[ "$status" == 200 ]] && status=201
  fi
  if [[ "$status" != 201 ]]; then
    fail "fixtures" "POST /api/collection-definitions answered $status: $(one_line "$(cat "$WORK/reply.json")")"
    finish
  fi
  printf -v "$1" '%s' "$(jq -r '.data.relationships.collection.data.id' "$WORK/reply.json")"
}

define TARGET_ID "$(jq -n -c --arg name "$TARGET" '{name: $name, displayName: "Target", fields: [{name: "label", type: "STRING"}]}')"
define MAIN_ID "$(jq -n -c --arg name "$MAIN" --arg target "$TARGET" '{
  name: $name, displayName: "Main",
  fields: [
    {name: "s", type: "STRING", unique: true},
    {name: "t", type: "TEXT"},
    {name: "i", type: "INTEGER"},
    {name: "l", type: "LONG"},
    {name: "d", type: "DOUBLE"},
    {name: "b", type: "BOOLEAN"},
    {name: "dt", type: "DATE"},
    {name: "ts", type: "DATETIME"},
    {name: "j", type: "JSON"},
    {name: "fooBar", type: "STRING"},
    {name: "lk", type: "LOOKUP", reference: {collection: $target}},
    {name: "md", type: "MASTER_DETAIL", reference: {collection: $target}}
  ]}')"

TABLE_SQL="to_regclass(format('%I.%I', $(sql_lit "$SCHEMA"), $(sql_lit "$MAIN")))"
TARGET_SQL="to_regclass(format('%I.%I', $(sql_lit "$SCHEMA"), $(sql_lit "$TARGET")))"

# check <case> <expected> <sql>: one row of output must equal <expected>.
check() {
  local got
  try got admin_sql "$3"
  if ((TRY_RC != 0)); then
    fail "$1" "query failed: $(one_line "$got")"
  elif [[ "$got" == "$2" ]]; then
    pass "$1"
  else
    fail "$1" "want '$(one_line "$2")', got '$(one_line "$got")'"
  fi
}

# --- cases ----------------------------------------------------------------------------------
# has_table_privilege with a list is true when ANY listed privilege is held, so each DML
# privilege is checked on its own.

check "data schema is t_ and the tenant id" "$SCHEMA|kn_platform" "
  SELECT t.data_schema || '|' || pg_get_userbyid(n.nspowner)
    FROM public.tenant t JOIN pg_namespace n ON n.nspname = t.data_schema
   WHERE t.id = $(sql_lit "$TENANT_ID")"

check "system columns and keys" \
  "id uuid t -|tenant_id uuid t -|created_at timestamp with time zone t now()|created_by uuid f -|updated_at timestamp with time zone t -|updated_by uuid f -" "
  SELECT string_agg(a.attname || ' ' || format_type(a.atttypid, a.atttypmod) || ' '
                    || CASE WHEN a.attnotnull THEN 't' ELSE 'f' END || ' '
                    || coalesce(pg_get_expr(d.adbin, d.adrelid), '-'), '|' ORDER BY a.attnum)
    FROM pg_attribute a LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum
   WHERE a.attrelid = $TABLE_SQL AND a.attnum > 0 AND NOT a.attisdropped
     AND a.attname IN ('id', 'tenant_id', 'created_at', 'created_by', 'updated_at', 'updated_by')"

check "field columns have their storage type" \
  "b boolean|d double precision|dt date|foo_bar text|i integer|j jsonb|l bigint|lk uuid|md uuid|org_node_id uuid|s text|t text|ts timestamp with time zone" "
  SELECT string_agg(a.attname || ' ' || format_type(a.atttypid, a.atttypmod), '|' ORDER BY a.attname)
    FROM pg_attribute a
   WHERE a.attrelid = $TABLE_SQL AND a.attnum > 0 AND NOT a.attisdropped
     AND a.attname NOT IN ('id', 'tenant_id', 'created_at', 'created_by', 'updated_at', 'updated_by')"

check "field columns are nullable with no default" "0" "
  SELECT count(*)
    FROM pg_attribute a LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum
   WHERE a.attrelid = $TABLE_SQL AND a.attnum > 0 AND NOT a.attisdropped
     AND a.attname NOT IN ('id', 'tenant_id', 'created_at', 'created_by', 'updated_at', 'updated_by', 'org_node_id')
     AND (a.attnotnull OR d.adbin IS NOT NULL)"

check "column names are stored snake_case" "foo_bar" "
  SELECT column_name FROM public.field
   WHERE collection_id = $(sql_lit "$MAIN_ID") AND name = 'fooBar'"

# Both directions: no active non-audit field without its column, no column without its field.
check "every field row has its column" "" "
  WITH cols AS (
    SELECT a.attname::text AS col FROM pg_attribute a
     WHERE a.attrelid = $TABLE_SQL AND a.attnum > 0 AND NOT a.attisdropped
       AND a.attname NOT IN ('id', 'tenant_id', 'created_at', 'created_by', 'updated_at', 'updated_by', 'org_node_id')),
  rows AS (
    SELECT column_name AS col FROM public.field
     WHERE collection_id = $(sql_lit "$MAIN_ID")
       AND name NOT IN ('createdAt', 'createdBy', 'updatedAt', 'updatedBy'))
  SELECT coalesce(string_agg(coalesce(c.col, '-') || '/' || coalesce(r.col, '-'), ','), '')
    FROM cols c FULL JOIN rows r ON r.col = c.col
   WHERE c.col IS NULL OR r.col IS NULL"

# confdeltype: n = SET NULL, c = CASCADE, r = RESTRICT; confdelsetcols (PostgreSQL 15+).
# Before slice p2/12 the table also has fk_<t>_tenant; from p2/12 it has none (spec p2/12 R1).
REFERENCE_KEYS="fk_${MAIN}_lk (tenant_id,lk) -> ${TARGET} (tenant_id,id) n {lk}|fk_${MAIN}_md (tenant_id,md) -> ${TARGET} (tenant_id,id) c {}"
if ! p212_built; then
  REFERENCE_KEYS+="|fk_${MAIN}_tenant (tenant_id) -> tenant (id) r {}"
fi
check "reference keys are composite with SET NULL or CASCADE" "$REFERENCE_KEYS" "
  SELECT string_agg(k.conname || ' ('
           || (SELECT string_agg(attname, ',' ORDER BY ord) FROM unnest(k.conkey) WITH ORDINALITY u(n, ord)
                JOIN pg_attribute ON attrelid = k.conrelid AND attnum = u.n) || ') -> '
           || (SELECT relname FROM pg_class WHERE oid = k.confrelid) || ' ('
           || (SELECT string_agg(attname, ',' ORDER BY ord) FROM unnest(k.confkey) WITH ORDINALITY u(n, ord)
                JOIN pg_attribute ON attrelid = k.confrelid AND attnum = u.n) || ') '
           || k.confdeltype::text || ' {'
           || coalesce((SELECT string_agg(attname, ',') FROM unnest(k.confdelsetcols) u(n)
                JOIN pg_attribute ON attrelid = k.conrelid AND attnum = u.n), '') || '}', '|' ORDER BY k.conname)
    FROM pg_constraint k
   WHERE k.conrelid = $TABLE_SQL AND k.contype = 'f'"

check "unique and reference indexes" \
  "co_${MAIN} f (tenant_id, created_at, id)|ix_${MAIN}_lk f (tenant_id, lk)|ix_${MAIN}_md f (tenant_id, md)|no_${MAIN} f (tenant_id, org_node_id, created_at, id)|pk_${MAIN} t (id)|tk_${MAIN} t (tenant_id, id)|uq_${MAIN}_s t (tenant_id, s)" "
  SELECT string_agg(c.relname || ' ' || CASE WHEN i.indisunique THEN 't' ELSE 'f' END || ' '
                    || regexp_replace(pg_get_indexdef(i.indexrelid), '^.* USING btree ', ''), '|' ORDER BY c.relname)
    FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid
   WHERE i.indrelid = $TABLE_SQL"

check "RLS is forced with one tenant_isolation policy" "t t org_node_reach *,org_node_root_insert a,org_node_root_update w,tenant_isolation *" "
  SELECT CASE WHEN c.relrowsecurity THEN 't' ELSE 'f' END || ' '
         || CASE WHEN c.relforcerowsecurity THEN 't' ELSE 'f' END || ' '
         || (SELECT string_agg(p.polname || ' ' || p.polcmd::text, ',' ORDER BY p.polname) FROM pg_policy p WHERE p.polrelid = c.oid)
    FROM pg_class c WHERE c.oid = $TABLE_SQL"

check "owned by kn_platform, DML only for the app role" "kn_platform t f f f t f kn_platform" "
  SELECT pg_get_userbyid(c.relowner) || ' '
         || (has_table_privilege($(sql_lit "$APP_ROLE"), c.oid, 'SELECT')
             AND has_table_privilege($(sql_lit "$APP_ROLE"), c.oid, 'INSERT')
             AND has_table_privilege($(sql_lit "$APP_ROLE"), c.oid, 'UPDATE')
             AND has_table_privilege($(sql_lit "$APP_ROLE"), c.oid, 'DELETE'))::text::char || ' '
         || has_table_privilege($(sql_lit "$APP_ROLE"), c.oid, 'TRUNCATE')::text::char || ' '
         || has_table_privilege($(sql_lit "$APP_ROLE"), c.oid, 'REFERENCES')::text::char || ' '
         || has_table_privilege($(sql_lit "$APP_ROLE"), c.oid, 'TRIGGER')::text::char || ' '
         || has_schema_privilege($(sql_lit "$APP_ROLE"), $(sql_lit "$SCHEMA"), 'USAGE')::text::char || ' '
         || has_schema_privilege($(sql_lit "$APP_ROLE"), $(sql_lit "$SCHEMA"), 'CREATE')::text::char || ' '
         || pg_get_userbyid((SELECT relowner FROM pg_class WHERE oid = $TARGET_SQL))
    FROM pg_class c WHERE c.oid = $TABLE_SQL"

# spec p2/12 R1, R2: no foreign key to public.tenant on either table, and each has exactly one
# CHECK, ck_<t>_tenant, pinning tenant_id to the data schema's tenant.
if p212_built; then
  check "the tenant id is pinned by a CHECK, not a foreign key" \
    "${MAIN}: ck_${MAIN}_tenant CHECK ((tenant_id = '${TENANT_ID}'::uuid))|${TARGET}: ck_${TARGET}_tenant CHECK ((tenant_id = '${TENANT_ID}'::uuid))" "
    SELECT string_agg(c.relname || ': ' || coalesce((
             SELECT string_agg(k.conname || ' ' || pg_get_constraintdef(k.oid), ',' ORDER BY k.conname)
               FROM pg_constraint k
              WHERE k.conrelid = c.oid
                AND (k.contype = 'c' OR (k.contype = 'f' AND k.confrelid = 'public.tenant'::regclass))), '-'),
           '|' ORDER BY c.relname)
      FROM pg_class c WHERE c.oid IN ($TABLE_SQL, $TARGET_SQL)"
fi

finish
