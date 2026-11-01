#!/usr/bin/env bash
# P1.02 — pinned per-tenant database logins on a running Kelta Next stack (spec:
# kn-dev/specs/p1/02-kn-db.md, R10, "Policy contract" and Q3).
#
# Draft for kn-acceptance `platform/` (Kelta Next suite), Kelta Next only. Status: not yet run
# on a Kelta Next stack (see README.md).
#
# kn-db's own R10 tests run on tables the test creates. This probe runs R10 against the stack's
# real policies, kn_pinned_tenant() and tenant_db_role, which kn-core's migrations create. It
# needs nothing from the app: the superuser plants two fixture tenants A and B, creates a
# throwaway login role, grants it SELECT on every table in SCHEMAS, and pins it to A with a
# tenant_db_role row (role_name, and the column with the foreign key to tenant(id), whatever its
# name). Everything is removed on exit.
#
# Cases:
#   pinned role sees only its tenant with no, empty or foreign binding        R10
#   pinned role reads nothing from tenant_db_role or any platform table       R10
#   kn_pinned_tenant() is SECURITY DEFINER, STABLE, keyed on session_user,
#     with a fixed search_path and a BYPASSRLS owner                          R10, policy contract
# "An unpinned role follows its binding" (R10) is rls-isolation.sh's R2 case: the probe role
# there is unpinned.
#
# Environment: lib.sh's variables. The probe role is not used.
# shellcheck disable=SC2317  # cleanup and read helpers run indirectly, through on_exit and try
set -euo pipefail
shopt -s inherit_errexit
# shellcheck source=lib.sh
source "$(dirname "$0")/lib.sh"

echo "== rls-pinned"
require_stack

present="$(admin_sql "SELECT (to_regclass('public.tenant_db_role') IS NOT NULL)::text || ' '
                      || (to_regprocedure('public.kn_pinned_tenant()') IS NOT NULL)::text")"
if [[ "$present" != "true true" ]]; then
  fail "pin is provisioned" "want table tenant_db_role and function kn_pinned_tenant(); present = '$present'"
  finish
fi

plant_tenant T_A
plant_tenant T_B

PINNED_USER="acc_pinned_$(rand_hex 5)"
PINNED_PASSWORD="$(rand_hex 16)"
drop_pinned() {
  admin_sql "DELETE FROM public.tenant_db_role WHERE role_name = $(sql_lit "$PINNED_USER")" || true
  admin_script <<SQL
DROP OWNED BY $PINNED_USER;
DROP ROLE IF EXISTS $PINNED_USER;
SQL
}
on_exit drop_pinned

admin_script -v role="$PINNED_USER" -v password="$PINNED_PASSWORD" <<SQL >/dev/null
SELECT format('CREATE ROLE %I LOGIN NOINHERIT NOSUPERUSER NOBYPASSRLS NOCREATEROLE NOCREATEDB PASSWORD %L',
              :'role', :'password') \gexec
SELECT format('GRANT CONNECT ON DATABASE %I TO %I', current_database(), :'role') \gexec
SELECT format('GRANT USAGE ON SCHEMA %I TO %I', s, :'role'),
       format('GRANT SELECT ON ALL TABLES IN SCHEMA %I TO %I', s, :'role')
FROM unnest($SCHEMAS_SQL) AS s \gexec
SQL
# The pin's tenant column: the one-column foreign key to tenant(id) (tenant_id in today's shape).
pin_col="$(admin_sql "
  SELECT a.attname FROM pg_constraint c
  JOIN pg_attribute a ON a.attrelid = c.conrelid AND a.attnum = c.conkey[1]
  WHERE c.conrelid = 'public.tenant_db_role'::regclass AND c.contype = 'f'
    AND c.confrelid = 'public.tenant'::regclass AND cardinality(c.conkey) = 1
  ORDER BY a.attname LIMIT 1")"
insert_known public.tenant_db_role "id='$(new_uuid_v7)'" "role_name=$(sql_lit "$PINNED_USER")" \
  "${pin_col:-tenant_id}='$T_A'" "updated_at=now()"

pinned_script() { PGUSER="$PINNED_USER" PGPASSWORD="$PINNED_PASSWORD" _psql "$@"; }

# --- R10: the pin decides, whatever the binding says
name="pinned role sees only its tenant with no, empty or foreign binding"
all_tenants="SELECT coalesce(string_agg(id::text, ',' ORDER BY id), '-') FROM public.tenant;"
seen=""; out=""
try seen pinned_script <<SQL
$all_tenants
SET app.current_tenant_id = '';
$all_tenants
SET app.current_tenant_id = '$T_B';
$all_tenants
SQL

# Tenant tables: one line per table, "<table> <rows of a tenant other than A>". With no binding
# and with the empty one the generated statements run as they are. For the foreign binding each
# table is read bound to a tenant that has rows there (the superuser picks one), or to B when no
# other tenant has any, so a policy that ignores the pin shows up as rows.
foreign_rows="
  SELECT format('SELECT %L || '' '' || count(*) FROM %s WHERE tenant_id IS DISTINCT FROM %L::uuid',
                name, name, '$T_A')
  FROM ($KN_TABLES) k WHERE kind = 'tenant' ORDER BY name \gexec"
bindings="$(admin_script <<SQL
SELECT format('SELECT %L || ''|'' || coalesce((SELECT tenant_id::text FROM %s
                 WHERE tenant_id IS DISTINCT FROM %L::uuid LIMIT 1), %L)', name, name, '$T_A', '$T_B')
FROM ($KN_TABLES) k WHERE kind = 'tenant' ORDER BY name \gexec
SQL
)"
foreign_binding_rows=""
while IFS='|' read -r table binding; do
  [[ -n "$table" ]] || continue
  foreign_binding_rows+="SET app.current_tenant_id = $(sql_lit "$binding");"$'\n'
  foreign_binding_rows+="SELECT $(sql_lit "$table") || ' ' || count(*) FROM $table WHERE tenant_id IS DISTINCT FROM '$T_A'::uuid;"$'\n'
done <<<"$bindings"

leaks=""; tables=0
reads=("no binding" "RESET app.current_tenant_id;$foreign_rows"
       "empty binding" "SET app.current_tenant_id = '';$foreign_rows"
       "foreign binding" "$foreign_binding_rows")
for ((i = 0; i < ${#reads[@]}; i += 2)); do
  try out pinned_script <<<"${reads[i + 1]}"
  if ((TRY_RC != 0)); then
    leaks+="${leaks:+, }${reads[i]}: error $(one_line "$out")"
    continue
  fi
  scan_counts "$out"
  tables=$SCANNED
  [[ -z "$NONZERO" ]] || leaks+="${leaks:+, }${reads[i]}: $NONZERO"
done
expected="$(printf '%s\n%s\n%s' "$T_A" "$T_A" "$T_A")"
if [[ "$seen" == "$expected" && -z "$leaks" ]]; then
  pass "$name" "tenant + $tables tenant tables"
else
  problems=""
  [[ "$seen" == "$expected" ]] || problems="unfiltered tenant reads (no, empty, foreign binding) saw: $(one_line "$seen") (want A = $T_A each time)"
  [[ -z "$leaks" ]] || problems+="${problems:+; }other tenants' rows: $leaks"
  fail "$name" "$problems"
fi

# --- R10: no platform table is readable, even with SELECT granted (RLS forced, no policy)
name="pinned role reads nothing from tenant_db_role or any platform table"
present_rows="$(admin_sql "SELECT count(*) FROM public.tenant_db_role")"
platform_rows="
  SELECT format('SELECT %L || '' '' || count(*) FROM %s', name, name)
  FROM ($KN_TABLES) k WHERE kind = 'platform' OR k.oid = 'public.tenant_db_role'::regclass
  ORDER BY name \gexec"
try out pinned_script <<<"$platform_rows"
scan_counts "$out"
if ((TRY_RC == 0)) && [[ -z "$NONZERO" && "$present_rows" -gt 0 ]]; then
  pass "$name" "$SCANNED tables; tenant_db_role holds $present_rows rows"
elif ((TRY_RC != 0)); then
  fail "$name" "read failed: $(one_line "$out")"
else
  fail "$name" "rows read: ${NONZERO:-none}; tenant_db_role rows seen by the superuser: $present_rows"
fi

# --- the pin function's shape (policy contract: today's V201 shape with uuid types)
name="kn_pinned_tenant() is SECURITY DEFINER, STABLE, keyed on session_user, with a fixed search_path and a BYPASSRLS owner"
shape="$(admin_sql "
  SELECT concat_ws(', ',
    CASE WHEN NOT p.prosecdef THEN 'not SECURITY DEFINER' END,
    CASE WHEN p.provolatile <> 's' THEN 'volatility ' || p.provolatile::text END,
    CASE WHEN p.prorettype <> 'uuid'::regtype THEN 'returns ' || format_type(p.prorettype, NULL) END,
    CASE WHEN NOT coalesce(array_to_string(p.proconfig, ';'), '') ~ 'search_path=pg_catalog, *public'
         THEN 'search_path not fixed to pg_catalog, public' END,
    CASE WHEN pg_get_functiondef(p.oid) !~ 'session_user' THEN 'not keyed on session_user' END,
    CASE WHEN NOT r.rolbypassrls THEN 'owner ' || r.rolname::text || ' is not BYPASSRLS' END)
  FROM pg_proc p JOIN pg_roles r ON r.oid = p.proowner
  WHERE p.oid = 'public.kn_pinned_tenant()'::regprocedure")"
if [[ -z "$shape" ]]; then
  pass "$name"
else
  fail "$name" "$shape"
fi

finish
