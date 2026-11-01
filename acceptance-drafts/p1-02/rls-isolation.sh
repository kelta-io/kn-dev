#!/usr/bin/env bash
# P1.02 — tenant isolation in the database (spec: kn-dev/specs/p1/02-kn-db.md, R1–R4, R6, R7,
# R10, R15). Portable: every case should pass on today's stack and on the new one.
#
# Draft for kn-acceptance `platform/`. Status: not yet run. See README.md for the environment
# (lib.sh lists the connection variables). Extra variables:
#   APP_ROLE              required. The role the services connect as.
#   SESSION_USER_EXEMPT   comma-separated roles allowed to hold sessions besides the app role,
#                         the admin and the probe (for example a pgadmin login).
#   RLS_COVERAGE_EXEMPT   comma-separated tables the coverage check skips (default none).
set -euo pipefail
shopt -s inherit_errexit
# shellcheck source=lib.sh
source "$(dirname "$0")/lib.sh"
APP_ROLE="${APP_ROLE:?set APP_ROLE to the role the services connect as}"
SESSION_USER_EXEMPT="${SESSION_USER_EXEMPT:-}"
RLS_COVERAGE_EXEMPT="${RLS_COVERAGE_EXEMPT:-}"

sql_list() { # "a,b" -> 'a','b' (or '' when empty)
  local IFS=','; local out="" x
  for x in $1; do out+="${out:+,}'${x//\'/\'\'}'"; done
  printf '%s' "${out:-''}"
}

echo "== rls-isolation: STACK=$STACK"

# --- R15: the app role and the probe are subject to RLS; every service session is the app role
shape="$(admin_sql "SELECT rolsuper OR rolbypassrls FROM pg_roles WHERE rolname = '$APP_ROLE'")"
probe_shape="$(admin_sql "SELECT rolsuper OR rolbypassrls FROM pg_roles WHERE rolname = '$PROBE_USER'")"
if [[ "$shape" == "f" && "$probe_shape" == "f" ]]; then
  pass "app role is not superuser or BYPASSRLS"
else
  fail "app role is not superuser or BYPASSRLS" "app role '$APP_ROLE' -> '${shape:-missing}', probe -> '${probe_shape:-missing}'"
fi

others="$(admin_sql "
  SELECT string_agg(DISTINCT usename, ',') FROM pg_stat_activity
  WHERE datname = current_database() AND backend_type = 'client backend'
    AND usename NOT IN ('$APP_ROLE', '$ADMIN_USER', '$PROBE_USER', $(sql_list "$SESSION_USER_EXEMPT"))")"
app_sessions="$(admin_sql "SELECT count(*) FROM pg_stat_activity
  WHERE datname = current_database() AND usename = '$APP_ROLE'")"
if [[ -z "$others" && "$app_sessions" -gt 0 ]]; then
  pass "every service session is the app role ($app_sessions sessions)"
else
  fail "every service session is the app role" "other session users: '${others}', app role sessions: $app_sessions"
fi

# --- R1: catalog coverage (tenant_isolation present; admin_bypass deliberately not required)
uncovered="$(admin_sql "$TENANT_DERIVED_CTE
  SELECT string_agg(c.relname, ',' ORDER BY c.relname)
  FROM tenant_derived td JOIN pg_class c ON c.oid = td.relid
  WHERE c.relnamespace = 'public'::regnamespace
    AND c.relname <> 'tenant_db_role'
    AND c.relname NOT IN ($(sql_list "$RLS_COVERAGE_EXEMPT"))
    AND (NOT c.relrowsecurity OR NOT c.relforcerowsecurity
         OR NOT EXISTS (SELECT 1 FROM pg_policies p WHERE p.schemaname = 'public'
                        AND p.tablename = c.relname AND p.policyname = 'tenant_isolation'))")"
if [[ -z "$uncovered" ]]; then
  pass "every tenant-derived table is covered"
else
  fail "every tenant-derived table is covered" "uncovered: $uncovered"
fi

named_bad="$(admin_sql "
  SELECT string_agg(t, ',') FROM unnest(ARRAY['job_execution_log', 'kelta_migrations', 'password_history',
         'livekit_webhook_event', 'user_recovery_code', 'user_totp_secret']) AS t
  JOIN pg_class c ON c.relname = t AND c.relnamespace = 'public'::regnamespace
  WHERE NOT (c.relrowsecurity AND c.relforcerowsecurity)
     OR NOT EXISTS (SELECT 1 FROM pg_policies p WHERE p.schemaname = 'public'
                    AND p.tablename = t AND p.policyname = 'tenant_isolation')")"
if [[ -z "$named_bad" ]]; then
  pass "named tables are covered"
else
  fail "named tables are covered" "not covered: $named_bad"
fi

plant_fixture

# --- R2: reads see only the bound tenant, with no tenant filter in the SQL
seen_a="$(as_tenant "$T_A" "SELECT string_agg(id, ',' ORDER BY id) FROM platform_user WHERE id IN ('$U_A', '$U_B');")"
seen_b="$(as_tenant "$T_B" "SELECT string_agg(id, ',' ORDER BY id) FROM platform_user WHERE id IN ('$U_A', '$U_B');")"
leak="$(as_tenant "$T_A" "SELECT count(*) FROM platform_user WHERE tenant_id = '$T_B';")"
if [[ "$seen_a" == "$U_A" && "$seen_b" == "$U_B" && "$leak" == "0" ]]; then
  pass "bound to A, reads return only A"
else
  fail "bound to A, reads return only A" "A saw '$seen_a', B saw '$seen_b', A counted $leak of B's rows"
fi

# --- R3: writes cannot cross tenants
updated="$(as_tenant "$T_A" "WITH u AS (UPDATE platform_user SET first_name = 'x' WHERE id = '$U_B' RETURNING 1) SELECT count(*) FROM u;")"
deleted="$(as_tenant "$T_A" "WITH d AS (DELETE FROM platform_user WHERE id = '$U_B' RETURNING 1) SELECT count(*) FROM d;")"
if [[ "$updated" == "0" && "$deleted" == "0" ]]; then
  pass "cross-tenant update affects 0 rows"
else
  fail "cross-tenant update affects 0 rows" "update touched $updated, delete touched $deleted"
fi

err="$(as_tenant_err "$T_A" "INSERT INTO platform_user (id, tenant_id, email) VALUES ('$(new_uuid)', '$T_B', 'smuggled@example.invalid');")"
if [[ "$err" == *42501* ]]; then
  pass "cross-tenant insert fails 42501"
else
  fail "cross-tenant insert fails 42501" "got: ${err:-no error}"
fi

own="$(as_tenant "$T_A" "WITH i AS (INSERT INTO platform_user (id, tenant_id, email) VALUES ('$(new_uuid)', '$T_A', 'own@example.invalid') RETURNING 1) SELECT count(*) FROM i;")"
if [[ "$own" == "1" ]]; then
  pass "own-tenant insert works"
else
  fail "own-tenant insert works" "inserted '$own'"
fi

# --- R4: a child table with no tenant_id follows its parent
child_a="$(as_tenant "$T_A" "SELECT string_agg(id, ',') FROM collection_version WHERE id IN ('$V_A', '$V_B');")"
child_err="$(as_tenant_err "$T_A" "INSERT INTO collection_version (id, collection_id, version) VALUES ('$(new_uuid)', '$C_B', 2);")"
if [[ "$child_a" == "$V_A" && "$child_err" == *42501* ]]; then
  pass "child rows follow their parent"
else
  fail "child rows follow their parent" "A saw '$child_a'; attach to B's parent gave: ${child_err:-no error}"
fi

# --- R6: shared system rows are readable by both tenants and writable by neither
sys_id="$(system_collection_id)"
if [[ -z "$sys_id" ]]; then
  skip "system rows readable by both tenants, writable by neither" "no system collection seeded yet"
else
  read_a="$(as_tenant "$T_A" "SELECT count(*) FROM collection WHERE id = '$sys_id';")"
  read_b="$(as_tenant "$T_B" "SELECT count(*) FROM collection WHERE id = '$sys_id';")"
  write_a="$(as_tenant "$T_A" "WITH u AS (UPDATE collection SET description = description WHERE id = '$sys_id' RETURNING 1) SELECT count(*) FROM u;")"
  other="$(as_tenant "$T_A" "SELECT count(*) FROM collection WHERE id = '$C_B';")"
  if [[ "$read_a" == "1" && "$read_b" == "1" && "$write_a" == "0" && "$other" == "0" ]]; then
    pass "system rows readable by both tenants, writable by neither"
  else
    fail "system rows readable by both tenants, writable by neither" "read A=$read_a B=$read_b, write A=$write_a, B's own row seen by A=$other"
  fi
fi

# --- R7: the binding does not outlive its transaction (same session)
after="$(probe_script -v tenant="$T_A" <<'SQL'
BEGIN;
SELECT set_config('app.current_tenant_id', :'tenant', true) AS bound \gset
COMMIT;
SELECT coalesce(current_setting('app.current_tenant_id', true), '<null>');
SQL
)"
if [[ "$after" == "" || "$after" == "<null>" ]]; then
  pass "binding does not outlive its transaction"
else
  fail "binding does not outlive its transaction" "next statement saw '$after'"
fi

# --- R10: a binding that is not a tenant id matches no row
sentinel="$(as_tenant "__platform__" "SELECT count(*) FROM platform_user WHERE id IN ('$U_A', '$U_B');")"
stranger="$(as_tenant "$(new_uuid)" "SELECT count(*) FROM platform_user WHERE id IN ('$U_A', '$U_B');")"
if [[ "$sentinel" == "0" && "$stranger" == "0" ]]; then
  pass "a non-tenant binding matches no row"
else
  fail "a non-tenant binding matches no row" "sentinel saw $sentinel, unknown tenant saw $stranger"
fi

finish
