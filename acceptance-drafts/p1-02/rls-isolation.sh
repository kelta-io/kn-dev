#!/usr/bin/env bash
# P1.02 — tenant isolation on a running Kelta Next stack (spec: kn-dev/specs/p1/02-kn-db.md,
# R2 and R11).
#
# Draft for kn-acceptance `platform/` (Kelta Next suite), Kelta Next only. Status: not yet run
# on a Kelta Next stack (see README.md).
#
# Cases:
#   app role is neither superuser nor BYPASSRLS                      R11
#   every service session is the app role                            R11
#   bound to A, reads return only A                                  R2
#
# R2 plants two fixture tenants A and B (superuser, random ids, removed on exit) and reads as the
# probe role, bound the way TenantTx binds. `tenant` is read with no filter at all: bound to A it
# must return exactly A, bound to B exactly B. Every tenant table (a tenant_id column, discovered
# from the catalog) must return no row of another tenant while bound to A. At slice 02 `tenant`
# is the only kn-core table; later tables join the check without a change here. The detail says
# how many of them hold other tenants' rows, that is, how many checks were not vacuous.
#
# Environment: lib.sh's variables (PROBE_PASSWORD included), plus
#   APP_ROLE              required. The role the services connect as (the user in DATABASE_URL).
#   SESSION_USER_EXEMPT   comma-separated roles that may hold sessions besides the app role, the
#                         admin and the probe (for example a monitoring login).
set -euo pipefail
shopt -s inherit_errexit
# shellcheck source=lib.sh
source "$(dirname "$0")/lib.sh"
APP_ROLE="${APP_ROLE:?set APP_ROLE to the role the services connect as}"
SESSION_USER_EXEMPT="${SESSION_USER_EXEMPT:-}"

echo "== rls-isolation"
require_stack
require_probe_role

# --- R11: the app role is subject to RLS
name="app role is neither superuser nor BYPASSRLS"
shape="$(admin_sql "SELECT rolsuper::text || ' ' || rolbypassrls::text FROM pg_roles WHERE rolname = $(sql_lit "$APP_ROLE")")"
if [[ "$shape" == "false false" ]]; then
  pass "$name" "$APP_ROLE"
else
  fail "$name" "superuser/bypassrls of '$APP_ROLE' = '${shape:-no such role}'"
fi

# --- R11: every session on the database is the app role (or a known non-service login)
name="every service session is the app role"
exempt="$(sql_list "$ADMIN_USER,$PROBE_USER${SESSION_USER_EXEMPT:+,$SESSION_USER_EXEMPT}")"
others="$(admin_sql "
  SELECT coalesce(string_agg(DISTINCT usename::text || ' x' || n, ', '), '')
  FROM (SELECT usename, count(*) OVER (PARTITION BY usename) AS n FROM pg_stat_activity
        WHERE datname = current_database() AND backend_type = 'client backend'
          AND usename::text <> $(sql_lit "$APP_ROLE") AND usename::text NOT IN ($exempt)) s")"
app_sessions="$(admin_sql "
  SELECT count(*) FROM pg_stat_activity
  WHERE datname = current_database() AND backend_type = 'client backend'
    AND usename::text = $(sql_lit "$APP_ROLE")")"
if [[ -z "$others" && "$app_sessions" -gt 0 ]]; then
  pass "$name" "$app_sessions sessions"
elif [[ -n "$others" ]]; then
  fail "$name" "sessions of other roles: $others"
else
  fail "$name" "no session of '$APP_ROLE' on $PGDATABASE: is the stack serving?"
fi

# --- R2: bound to a tenant, reads return only that tenant's rows
name="bound to A, reads return only A"
plant_tenant T_A
plant_tenant T_B

all_tenants="SELECT coalesce(string_agg(id::text, ',' ORDER BY id), '-') FROM public.tenant;"
seen_a=""; seen_b=""; seen_foreign=""
try seen_a as_tenant "$T_A" "$all_tenants"
try seen_b as_tenant "$T_B" "$all_tenants"

# One line per tenant table: "<table> <rows of another tenant>".
foreign_rows_sql="
  SELECT format('SELECT %L || '' '' || count(*) FROM %s WHERE tenant_id IS DISTINCT FROM %L::uuid',
                name, name, :'tenant')
  FROM ($KN_TABLES) k WHERE kind = 'tenant' ORDER BY name \gexec"
present_foreign="$(admin_script -v tenant="$T_A" <<<"$foreign_rows_sql")"
scan_counts "$present_foreign"
nonvacuous=$NONZERO_N
try seen_foreign as_tenant "$T_A" "$foreign_rows_sql"
if ((TRY_RC == 0)); then
  scan_counts "$seen_foreign"
  tables=$SCANNED; leaks="$NONZERO"
else
  tables="?"; leaks="read failed: $(one_line "$seen_foreign")"
fi

if [[ "$seen_a" == "$T_A" && "$seen_b" == "$T_B" && -z "$leaks" ]]; then
  pass "$name" "tenant + $tables tenant tables, $nonvacuous of them holding other tenants' rows"
else
  fail "$name" "unfiltered tenant read: A saw '$(one_line "$seen_a")', B saw '$(one_line "$seen_b")'; other tenants' rows seen by A: ${leaks:-none}"
fi

finish
