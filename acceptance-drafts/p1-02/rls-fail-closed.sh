#!/usr/bin/env bash
# P1.02 — the platform path fails closed (spec: kn-dev/specs/p1/02-kn-db.md, C2, C15).
#
# Draft for kn-acceptance `platform/`. Status: not yet run. New-stack only: every case checks a
# deliberate change and fails on today's stack by design. Today `admin_bypass` admits every row
# when app.current_tenant_id is '' (the value Postgres leaves behind after any transaction-scoped
# binding), so a recycled or explicitly blanked session reads every tenant. Run with STACK=kn.
# With STACK=today and SHOW_TODAY=1 the cases run anyway and report XFAIL, which documents the
# bug instead of hiding it.
#
# Environment: lib.sh's variables, plus
#   APP_ROLE        required. The role the services connect as.
#   APP_PASSWORD    optional. The app role's password; enables "app role cannot alter tables".
#   SHOW_TODAY      optional. "1" runs the cases on today's stack and reports XFAIL.
set -euo pipefail
shopt -s inherit_errexit
# shellcheck source=lib.sh
source "$(dirname "$0")/lib.sh"
APP_ROLE="${APP_ROLE:?set APP_ROLE to the role the services connect as}"
APP_PASSWORD="${APP_PASSWORD:-}"
SHOW_TODAY="${SHOW_TODAY:-0}"

if [[ "$STACK" != "kn" && "$SHOW_TODAY" != "1" ]]; then
  printf 'SKIP   rls-fail-closed: new-stack only (set SHOW_TODAY=1 to see today'"'"'s behaviour)\n'
  exit 0
fi

# On today's stack a failing case is the documented bug: report it as XFAIL.
check() { # check <name> <ok:0|1> <detail>
  if [[ "$2" == "1" ]]; then pass "$1"
  elif [[ "$STACK" == "kn" ]]; then fail "$1" "$3"
  else xfail "$1" "$3 (today's admin_bypass, spec 02 C2)"
  fi
}

echo "== rls-fail-closed: STACK=$STACK"
plant_fixture

# --- recycled session: bind A in one transaction, then read with no binding in the next
recycled="$(probe_script -v tenant="$T_A" <<SQL
BEGIN;
SELECT set_config('app.current_tenant_id', :'tenant', true) AS bound \gset
COMMIT;
SELECT count(*) FROM platform_user WHERE id IN ('$U_A', '$U_B');
SQL
)"
check "recycled session sees no rows" "$([[ "$recycled" == "0" ]] && echo 1 || echo 0)" "saw $recycled of 2 rows"

# --- the empty binding, set explicitly
blank="$(probe_script <<SQL
SET app.current_tenant_id = '';
SELECT count(*) FROM platform_user WHERE id IN ('$U_A', '$U_B');
SQL
)"
check "empty binding sees no rows" "$([[ "$blank" == "0" ]] && echo 1 || echo 0)" "saw $blank of 2 rows"

# --- an unbound write
write_err="$(probe_script <<SQL 2>&1 >/dev/null || true
BEGIN;
SET LOCAL app.current_tenant_id = '';
INSERT INTO platform_user (id, tenant_id, email) VALUES ('$(new_uuid)', '$T_A', 'unbound@example.invalid');
ROLLBACK;
SQL
)"
check "unbound insert fails" "$([[ "$write_err" == *42501* ]] && echo 1 || echo 0)" "insert was accepted"

# --- catalog: no bypass policy, and no policy that compares the binding with ''
bypass="$(admin_sql "
  SELECT string_agg(DISTINCT tablename, ',') FROM pg_policies
  WHERE schemaname = 'public'
    AND (policyname = 'admin_bypass'
         OR coalesce(qual, '') ~ 'current_tenant_id.*= *''''::text'
         OR coalesce(with_check, '') ~ 'current_tenant_id.*= *''''::text')")"
check "no admin_bypass policy" "$([[ -z "$bypass" ]] && echo 1 || echo 0)" "bypass on: ${bypass:0:200}"

# --- ownership: kn_platform owns every table; the app role cannot alter one
not_owned="$(admin_sql "
  SELECT string_agg(c.relname, ',') FROM pg_class c
  WHERE c.relnamespace = 'public'::regnamespace AND c.relkind = 'r'
    AND pg_get_userbyid(c.relowner) <> 'kn_platform'")"
alter_ok=1
alter_detail="app role password not given; ownership checked only"
if [[ -n "$APP_PASSWORD" ]]; then
  alter_err="$(PGUSER="$APP_ROLE" PGPASSWORD="$APP_PASSWORD" _psql <<'SQL' 2>&1 >/dev/null || true
BEGIN;
ALTER TABLE platform_user NO FORCE ROW LEVEL SECURITY;
ROLLBACK;
SQL
)"
  if [[ "$alter_err" == *42501* || "$alter_err" == *"must be owner"* ]]; then
    alter_detail="app role refused"
  else
    alter_ok=0; alter_detail="ALTER TABLE was accepted"
  fi
fi
owned_ok=0; [[ -z "$not_owned" && "$alter_ok" == "1" ]] && owned_ok=1
check "kn tables are owned by kn_platform and the app role cannot alter them" "$owned_ok" \
  "not owned by kn_platform: '${not_owned:0:200}'; $alter_detail"

finish
