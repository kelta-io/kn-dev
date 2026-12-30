# shellcheck shell=bash disable=SC2034  # the variables here are read by the scripts that source it
# Shared helpers for the Kelta Next SQL probes (P1.02 onward). Source it; do not run it.
#
# Kelta Next only: every helper assumes a Kelta Next database (spec p1/02, "Database and role
# contract"): the `kn_platform` role, the `tenant` table and kn-core's migrations applied.
#
# Connection (libpq variables, shared by every connection):
#   PGHOST, PGPORT (default 5432), PGDATABASE   the Kelta Next database
#   ADMIN_USER, ADMIN_PASSWORD                  a superuser: plants and removes fixtures, reads
#                                               the catalog and pg_stat_activity, creates and
#                                               drops throwaway roles and databases
#   PROBE_USER (default acc_probe), PROBE_PASSWORD
#                                               the probe role from P1.02's
#                                               provision-probe-role.sql; only P1.02's
#                                               rls-isolation.sh connected as it (both retired
#                                               with the Phase 1 drafts)
#   SCHEMAS (default public)                    comma-separated schemas whose tables the probes
#                                               discover and check
#   TENANT_STATUS (default ACTIVE)              the `tenant.status` value fixture tenants get
#   TENANT_EDITION (default acc)                the `tenant.edition` of a fixture tenant when
#                                               there is no `tier` table to take a code from
#   PSQL_TIMEOUT (default 30)                   seconds per psql call
#
# Output: one line per case, `PASS`, `FAIL` or `SKIP`, then the case name, then any detail.
# The script exits non-zero only when a case failed; a script that stops before its verdict
# (bad connection, missing role) prints one FAIL line saying so.
#
# Needs bash 3.2+, psql 15+, timeout and od.

FAILURES=0
_CLEANUPS=()

pass() { if [[ -n "${2:-}" ]]; then printf 'PASS   %s (%s)\n' "$1" "$2"; else printf 'PASS   %s\n' "$1"; fi; }
fail() { printf 'FAIL   %s: %s\n' "$1" "$2"; FAILURES=$((FAILURES + 1)); }
skip() { printf 'SKIP   %s: %s\n' "$1" "$2"; }
finish() { FINISHED=1; exit $((FAILURES == 0 ? 0 : 1)); }

# on_exit <function>: runs the function when the script exits, last registered first.
on_exit() { _CLEANUPS+=("$1"); }
_on_exit() {
  local rc=$? i
  # bash 3.2 (macOS) ends with 0 when an unset variable stops a script that has an EXIT trap.
  if ((rc == 0)) && [[ -z "${FINISHED:-}" ]]; then rc=1; fi
  for ((i = ${#_CLEANUPS[@]} - 1; i >= 0; i--)); do "${_CLEANUPS[i]}" >/dev/null 2>&1 || true; done
  if ((rc != 0 && FAILURES == 0)); then
    printf 'FAIL   %s: stopped with exit %s before a verdict (see the error above)\n' "${0##*/}" "$rc"
  fi
  exit "$rc"
}
trap _on_exit EXIT

: "${PGHOST:?set PGHOST}" "${PGDATABASE:?set PGDATABASE}"
: "${ADMIN_USER:?set ADMIN_USER}" "${ADMIN_PASSWORD:?set ADMIN_PASSWORD}"
export PGHOST PGDATABASE
export PGPORT="${PGPORT:-5432}"
PROBE_USER="${PROBE_USER:-acc_probe}"
SCHEMAS="${SCHEMAS:-public}"
TENANT_STATUS="${TENANT_STATUS:-ACTIVE}"
TENANT_EDITION="${TENANT_EDITION:-acc}"
PSQL_TIMEOUT="${PSQL_TIMEOUT:-30}"

# --- values -------------------------------------------------------------------------------

# rand_hex <bytes>: 2 × bytes lower-case hex digits.
rand_hex() { od -An -N"$1" -tx1 /dev/urandom | tr -d ' \n'; }

# rand_digits <n>: n random bytes as decimal digits. For passwords: kn-identity refuses one holding
# a 3-character segment of the account's email local part, and hex can spell `acc` of `acc-…@`.
rand_digits() { od -An -N"$1" -tu1 /dev/urandom | tr -d ' \n'; }

# new_uuid_v7: a UUIDv7-shaped id (48-bit Unix milliseconds, version 7, RFC 4122 variant).
new_uuid_v7() {
  local ms h r
  if [[ -n "${EPOCHREALTIME:-}" ]]; then ms=$((${EPOCHREALTIME/[.,]/} / 1000)); else ms="$(jq -n 'now * 1000 | floor')"; fi
  printf -v h '%012x' "$ms"
  r="$(rand_hex 10)"
  printf '%s-%s-7%s-%x%s-%s\n' "${h:0:8}" "${h:8:4}" "${r:0:3}" $(((16#${r:3:1} & 3) | 8)) "${r:4:3}" "${r:7:12}"
}

# sql_lit <text>: the text as a SQL string literal.
sql_lit() { printf "'%s'" "${1//\'/\'\'}"; }

# sql_list <a,b,...>: 'a','b',... ('' when empty), for NOT IN lists.
sql_list() {
  local IFS=',' out="" x
  for x in $1; do [[ -n "$x" ]] && out+="${out:+,}$(sql_lit "$x")"; done
  printf '%s' "${out:-''}"
}

_schema_names=()
IFS=',' read -r -a _schema_names <<<"$SCHEMAS"
for _s in ${_schema_names[@]+"${_schema_names[@]}"}; do
  [[ "$_s" =~ ^[a-z_][a-z0-9_]*$ ]] || { echo "SCHEMAS: '$_s' is not a plain schema name" >&2; exit 2; }
done
# SQL array of the schema names, for `nspname::text = ANY (...)`.
SCHEMAS_SQL="ARRAY[$(sql_list "$SCHEMAS")]::text[]"
unset _s

# stored_wire_id <prefix> <wire id>: canonical typed base-62 UUID for internal SQL only.
# API calls must keep the original wire id (p10/09 R1–R2, R21–R26).
stored_wire_id() {
  python3 - "$1" "$2" <<'PYTHON'
import re
import sys
import uuid

prefix, wire = sys.argv[1:]
alphabet = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz"
if not re.fullmatch("[a-z]{3}", prefix) or not re.fullmatch(prefix + "_[0-9A-Za-z]{22}", wire):
    sys.exit("invalid typed wire id")
value = 0
for letter in wire[4:]:
    value = value * 62 + alphabet.index(letter)
if value >= 1 << 128:
    sys.exit("wire id is outside UUID width")
print(uuid.UUID(int=value))
PYTHON
}

# collection_prefix <ASCII fixture name> <attempt>: match acceptance/support/wire.ts.
collection_prefix() {
  python3 - "$1" "$2" <<'PYTHON'
import re
import sys

name, attempt = sys.argv[1:]
if not re.fullmatch("[a-z][a-z0-9_]*", name) or not re.fullmatch("[0-7]", attempt):
    sys.exit("invalid collection fixture prefix input")
mask = (1 << 32) - 1
value = (2166136261 + int(attempt) * 16777619) & mask
for byte in name.encode("ascii"):
    value = ((value ^ byte) * 16777619) & mask
letters = []
for _ in range(3):
    letters.append(chr(97 + value % 26))
    value = ((value // 26) ^ (value << 5)) & mask
print("".join(letters))
PYTHON
}

# define_probe_collection <var> <json attributes> <case label> [recover-name]
# Uses the caller's api helper and reply.json. Retry only a precise idPrefix collision.
# A name collision recovery, where explicitly enabled, must find the exact planned prefix.
# This is a fixture write, not a substitute for any of the caller's counted assertions.
define_probe_collection() {
  local result_var="$1" attributes="$2" case_label="$3" recover_name="${4:-}"
  local name status prefix body collection_id attempt
  name="$(jq -er '.name | select(type == "string")' <<<"$attributes")"
  if [[ ! "$name" =~ ^[a-z][a-z0-9_]*$ ]]; then
    fail "$case_label" "invalid collection fixture name"
    finish
  fi
  for attempt in {0..7}; do
    prefix="$(collection_prefix "$name" "$attempt")"
    body="$(jq -nc --argjson attributes "$attributes" --arg prefix "$prefix" \
      '{data: {type: "collection-definitions", attributes: ($attributes + {idPrefix: $prefix})}}')"
    status="$(api POST /api/collection-definitions "$body")"
    if [[ "$status" == 400 || "$status" == 409 ]] && jq -e \
        'any(.errors[]?; (.code == "unique" or .code == "UNIQUE_VIOLATION") and .source.pointer == "/data/attributes/idPrefix")' \
        "$WORK/reply.json" >/dev/null 2>&1 && ((attempt < 7)); then
      continue
    fi
    if [[ "$recover_name" == recover-name && "$status" == 400 ]] && jq -e \
        '.errors[0].code == "unique" and .errors[0].source.pointer == "/data/attributes/name"' \
        "$WORK/reply.json" >/dev/null 2>&1; then
      status="$(api GET "/api/collection-definitions/$name")"
      [[ "$status" == 200 ]] && status=201
    fi
    break
  done
  if [[ "$status" != 201 ]]; then
    fail "$case_label" "POST /api/collection-definitions answered $status: $(one_line "$(cat "$WORK/reply.json")")"
    finish
  fi
  collection_id="$(jq -er '.data.relationships.collection.data | select(.type == "collections") | .id | select(type == "string")' "$WORK/reply.json")"
  if ! stored_wire_id col "$collection_id" >/dev/null ||
      ! jq -e --arg id "$collection_id" --arg name "$name" --arg prefix "$prefix" \
        'any(.included[]?; .type == "collections" and .id == $id and .attributes.name == $name and .attributes.idPrefix == $prefix)' \
        "$WORK/reply.json" >/dev/null; then
    fail "$case_label" "collection definition does not match the requested name and immutable prefix"
    finish
  fi
  printf -v "$result_var" '%s' "$collection_id"
}

# --- connections ----------------------------------------------------------------------------

_psql() { timeout "$PSQL_TIMEOUT" psql -X -q -A -t -v ON_ERROR_STOP=1 -v VERBOSITY=verbose "$@"; }

# admin_sql <sql> [psql args]: one statement as the superuser; prints rows (`|` between columns).
# No psql variables: quote values with sql_lit.
# In a subshell: bash 3.2's posix mode would keep PGUSER, and later statements would run as the superuser.
admin_sql() { local sql="$1"; shift; (export PGUSER="$ADMIN_USER" PGPASSWORD="$ADMIN_PASSWORD"; _psql "$@" -c "$sql"); }

# admin_script [psql args]: runs stdin as the superuser in one session; psql variables work.
admin_script() { (export PGUSER="$ADMIN_USER" PGPASSWORD="$ADMIN_PASSWORD"; _psql "$@"); }

# probe_script [psql args]: runs stdin as the probe role in one session.
probe_script() {
  : "${PROBE_PASSWORD:?set PROBE_PASSWORD (see provision-probe-role.sql)}"
  PGUSER="$PROBE_USER" PGPASSWORD="$PROBE_PASSWORD" _psql "$@"
}

# as_tenant <tenant id> <sql>: one probe transaction bound the way TenantTx binds it, rolled
# back; prints rows. The SQL may use :'tenant'.
as_tenant() {
  probe_script -v tenant="$1" <<SQL
BEGIN;
SELECT set_config('app.current_tenant_id', :'tenant', true) AS bound \gset
$2
ROLLBACK;
SQL
}

# try <var> <command> [args]: runs the command on this function's stdin, stores its stdout and
# stderr in <var> and its exit code in TRY_RC; never fails. For reads a case expects to work:
# an error there becomes that case's FAIL instead of stopping the script.
TRY_RC=0
try() {
  local _var="$1" _out
  shift
  TRY_RC=0
  _out="$("$@" 2>&1)" || TRY_RC=$?
  printf -v "$_var" '%s' "$_out"
}

# one_line <text>: the text on one line, at most 300 characters.
one_line() { local s="${1//$'\n'/ | }"; printf '%s' "${s:0:300}"; }

# scan_counts <lines>: reads "<table> <count>" lines. Sets SCANNED to the number of lines,
# NONZERO to "<table>: <count>, ..." for every count that is not 0, and NONZERO_N to how many.
SCANNED=0
NONZERO=""
NONZERO_N=0
scan_counts() {
  local table rows
  SCANNED=0; NONZERO=""; NONZERO_N=0
  while read -r table rows; do
    [[ -n "$table" ]] || continue
    SCANNED=$((SCANNED + 1))
    if [[ "$rows" != "0" ]]; then
      NONZERO+="${NONZERO:+, }$table: $rows"
      NONZERO_N=$((NONZERO_N + 1))
    fi
  done <<<"$1"
}

# --- preconditions --------------------------------------------------------------------------

# require_stack: the admin is a superuser and the database is a migrated Kelta Next database.
require_stack() {
  local shape
  shape="$(admin_sql "SELECT (SELECT rolsuper FROM pg_roles WHERE rolname = current_user)::text
                      || ' ' || EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'kn_platform')::text
                      || ' ' || (to_regclass('public.tenant') IS NOT NULL)::text")"
  if [[ "$shape" != "true true true" ]]; then
    fail "stack precondition" "want a superuser ADMIN_USER, role kn_platform and table public.tenant; got superuser/kn_platform/tenant = '$shape'"
    finish
  fi
}

# require_probe_role: the probe is subject to RLS, holds no membership and is not pinned, so it
# follows its binding like the app role.
require_probe_role() {
  local shape pinned="false"
  shape="$(admin_sql "SELECT (rolsuper OR rolbypassrls)::text || ' '
                      || EXISTS (SELECT 1 FROM pg_auth_members m WHERE m.member = r.oid)::text
                      FROM pg_roles r WHERE rolname = $(sql_lit "$PROBE_USER")")"
  if [[ -z "$shape" ]]; then
    fail "probe role precondition" "role '$PROBE_USER' does not exist (run provision-probe-role.sql)"
    finish
  fi
  if [[ -n "$(admin_sql "SELECT 1 WHERE to_regprocedure('public.kn_pinned_tenant()') IS NOT NULL")" ]]; then
    pinned="$(probe_script <<<"SELECT (public.kn_pinned_tenant() IS NOT NULL)::text;")"
  fi
  if [[ "$shape $pinned" != "false false false" ]]; then
    fail "probe role precondition" "want '$PROBE_USER' not superuser or BYPASSRLS, no membership, not pinned; got bypass/member/pinned = '$shape $pinned' (re-run provision-probe-role.sql)"
    finish
  fi
}

# --- catalog --------------------------------------------------------------------------------

# KN_TABLES: a subquery over the kn tables in SCHEMAS, classified by the spec's terms:
#   kind 'self'      public.tenant (self-scoped: policy on id)
#   kind 'tenant'    a tenant table: it has a tenant_id column
#   kind 'platform'  every other table
# Columns: oid, name (regclass text, usable in FROM), nspname, relname, rls, forced, kind.
# Left out: the sqlx history tables (_kn_migrations_<repo>) and tables owned by an extension.
KN_TABLES="
  SELECT c.oid, c.oid::regclass::text AS name, n.nspname, c.relname,
         c.relrowsecurity AS rls, c.relforcerowsecurity AS forced,
         CASE WHEN c.oid = to_regclass('public.tenant') THEN 'self'
              WHEN EXISTS (SELECT 1 FROM pg_attribute a WHERE a.attrelid = c.oid
                           AND a.attname = 'tenant_id' AND a.attnum > 0 AND NOT a.attisdropped)
              THEN 'tenant'
              ELSE 'platform' END AS kind
  FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
  WHERE c.relkind IN ('r', 'p')
    AND n.nspname::text = ANY ($SCHEMAS_SQL)
    AND c.relname NOT LIKE '\_kn\_migrations\_%'
    AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.classid = 'pg_class'::regclass
                    AND d.objid = c.oid AND d.deptype = 'e')"

# --- fixtures -------------------------------------------------------------------------------

# insert_known <table> <column=SQL value>...: inserts one row as the superuser. Every NOT NULL
# column without a default must be given; given columns the table lacks are ignored. Refuses,
# naming the columns, when the table needs a value the probe does not know (a later slice added
# a required column: extend the caller).
insert_known() {
  local table="$1"; shift
  local kv name required catalog given value
  local cols=() vals=() missing=()
  catalog="$(admin_sql "SELECT attname, (attnotnull AND NOT atthasdef AND attidentity = '')::text
                        FROM pg_attribute WHERE attrelid = $(sql_lit "$table")::regclass
                          AND attnum > 0 AND NOT attisdropped AND attgenerated = ''
                        ORDER BY attnum")"
  while IFS='|' read -r name required; do
    [[ -n "$name" ]] || continue
    given=0
    for kv in "$@"; do
      if [[ "${kv%%=*}" == "$name" ]]; then given=1; value="${kv#*=}"; fi
    done
    if ((given)); then
      cols+=("$name"); vals+=("$value")
    elif [[ "$required" == "true" ]]; then
      missing+=("$name")
    fi
  done <<<"$catalog"
  if ((${#missing[@]})); then
    echo "insert_known: $table needs values this probe does not give: ${missing[*]}" >&2
    return 1
  fi
  local IFS=','
  admin_sql "INSERT INTO $table (${cols[*]}) VALUES (${vals[*]})" >/dev/null
}

FIXTURE_TENANTS=()

# plant_tenant <var>: inserts a fixture tenant as the superuser and stores its id in <var>.
# Random UUIDv7-shaped id, so concurrent runs and reruns never collide. Removed on exit. No
# package content: a later `migrate` installs it. It fills `name` and `edition` (slice p1/03;
# `edition` is the first `tier` code once that table exists, slice p1/04).
plant_tenant() {
  local id edition=""
  id="$(new_uuid_v7)"
  FIXTURE_TENANTS+=("$id")
  if [[ -n "$(admin_sql "SELECT 1 WHERE to_regclass('public.tier') IS NOT NULL")" ]]; then
    edition="$(admin_sql "SELECT code FROM public.tier ORDER BY code LIMIT 1")"
  fi
  insert_known public.tenant "id='$id'" "slug='acc-$(rand_hex 5)'" "data_schema='t_${id//-/}'" \
    "status=$(sql_lit "$TENANT_STATUS")" "name='Acceptance fixture'" \
    "edition=$(sql_lit "${edition:-$TENANT_EDITION}")" "created_at=now()" "updated_at=now()"
  printf -v "$1" '%s' "$id"
}

# Removes the fixture tenants and every row of theirs: each table with a tenant_id column, then
# the tenant rows, then a data schema named for them if a later slice created one. Foreign keys
# are not enforced during the delete (session_replication_role), so no table order is needed
# when a post-migrate step has installed content into a fixture tenant.
remove_fixture_tenants() {
  ((${#FIXTURE_TENANTS[@]})) || return 0
  local ids schemas id
  ids="{$(IFS=','; echo "${FIXTURE_TENANTS[*]}")}"
  schemas="{"
  for id in ${FIXTURE_TENANTS[@]+"${FIXTURE_TENANTS[@]}"}; do schemas+="t_${id//-/},"; done
  schemas="${schemas%,}}"
  admin_script -v ids="$ids" -v data_schemas="$schemas" <<'SQL'
BEGIN;
SET LOCAL session_replication_role = replica;
SELECT format('DELETE FROM %s WHERE tenant_id = ANY (%L::uuid[])', c.oid::regclass, :'ids')
FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
WHERE c.relkind IN ('r', 'p') AND NOT c.relispartition
  AND n.nspname NOT LIKE 'pg\_%' AND n.nspname <> 'information_schema'
  AND EXISTS (SELECT 1 FROM pg_attribute a WHERE a.attrelid = c.oid
              AND a.attname = 'tenant_id' AND a.attnum > 0 AND NOT a.attisdropped) \gexec
DELETE FROM public.tenant WHERE id = ANY (:'ids'::uuid[]);
SELECT format('DROP SCHEMA IF EXISTS %I CASCADE', s) FROM unnest(:'data_schemas'::text[]) AS s \gexec
COMMIT;
SQL
}
on_exit remove_fixture_tenants

source "$(dirname "${BASH_SOURCE[0]}")/secret-inventory.sh"
