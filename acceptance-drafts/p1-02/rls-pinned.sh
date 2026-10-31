#!/usr/bin/env bash
# P1.02 — pinned direct-login roles (spec: kn-dev/specs/p1/02-kn-db.md, R9, C10).
#
# Draft for kn-acceptance `platform/`. Status: not yet run.
#
# Creates a throwaway login role, pins it to tenant A in tenant_db_role, and checks that no
# binding it sets lets it see another tenant. The last case is a catalog check that every policy
# reading the binding also reads the pin. Today it fails on `notification` (V214) and
# `module_event_dead_letter` (V222) and is reported as XFAIL until the upstream fix lands
# (spec 02 C10, Q15); when it starts passing on today's stack the script says XPASS.
#
# Environment: lib.sh's variables. The admin creates and drops the pinned role.
set -euo pipefail
shopt -s inherit_errexit
# shellcheck source=lib.sh
source "$(dirname "$0")/lib.sh"

echo "== rls-pinned: STACK=$STACK"
plant_fixture

PINNED_USER="acc_pinned_$(rand_suffix)"
PINNED_PASSWORD="$(new_uuid)"
admin_sql "
  CREATE ROLE $PINNED_USER LOGIN NOINHERIT NOSUPERUSER NOBYPASSRLS PASSWORD '$PINNED_PASSWORD';
  GRANT USAGE ON SCHEMA public TO $PINNED_USER;
  GRANT SELECT ON platform_user, collection TO $PINNED_USER;
  INSERT INTO tenant_db_role (role_name, tenant_id) VALUES ('$PINNED_USER', '$T_A');" >/dev/null
cleanup_pinned() {
  admin_sql "DELETE FROM tenant_db_role WHERE role_name = '$PINNED_USER';
             DROP OWNED BY $PINNED_USER; DROP ROLE IF EXISTS $PINNED_USER;" >/dev/null 2>&1 || true
  remove_fixture
}
trap cleanup_pinned EXIT

pinned_script() { PGUSER="$PINNED_USER" PGPASSWORD="$PINNED_PASSWORD" _psql "$@"; }

# --- the pin decides, whatever the binding says
seen="$(pinned_script <<SQL
SELECT string_agg(id, ',' ORDER BY id) FROM platform_user WHERE id IN ('$U_A', '$U_B');
SET app.current_tenant_id = '';
SELECT string_agg(id, ',' ORDER BY id) FROM platform_user WHERE id IN ('$U_A', '$U_B');
SET app.current_tenant_id = '$T_B';
SELECT string_agg(id, ',' ORDER BY id) FROM platform_user WHERE id IN ('$U_A', '$U_B');
SQL
)"
expected="$(printf '%s\n%s\n%s' "$U_A" "$U_A" "$U_A")"
if [[ "$seen" == "$expected" ]]; then
  pass "pinned role sees only its tenant with no, empty or foreign binding"
else
  fail "pinned role sees only its tenant with no, empty or foreign binding" "saw: $(tr '\n' '|' <<<"$seen")"
fi

# --- shared system rows stay readable; other tenants' rows do not
sys_id="$(system_collection_id)"
if [[ -z "$sys_id" ]]; then
  skip "shared rows readable" "no system collection seeded yet"
else
  rows="$(pinned_script -c "SELECT count(*) FROM collection WHERE id IN ('$sys_id', '$C_A', '$C_B')")"
  if [[ "$rows" == "2" ]]; then
    pass "shared rows readable"
  else
    fail "shared rows readable" "saw $rows of the system row, A's row and B's row (want 2)"
  fi
fi

# --- the mapping table is not readable by the pinned role
denied="$(pinned_script -c "SELECT count(*) FROM tenant_db_role" 2>&1 || true)"
if [[ "$denied" == *"permission denied"* ]]; then
  pass "tenant_db_role denied"
else
  fail "tenant_db_role denied" "got: $denied"
fi

# --- kelta_pinned_tenant(): SECURITY DEFINER, STABLE, fixed search_path, keyed on session_user
shape="$(admin_sql "
  SELECT p.prosecdef::text || ' ' || p.provolatile || ' '
         || (array_to_string(p.proconfig, ',') LIKE '%search_path=pg_catalog, public%')::text || ' '
         || (pg_get_functiondef(p.oid) LIKE '%session_user%')::text
  FROM pg_proc p WHERE p.proname = 'kelta_pinned_tenant' AND p.pronamespace = 'public'::regnamespace")"
if [[ "$shape" == "true s true true" ]]; then
  pass "pin function shape"
else
  fail "pin function shape" "secdef/volatility/search_path/session_user = '${shape:-function missing}'"
fi

# --- C10: every policy that reads the binding also reads the pin
unpinned="$(admin_sql "
  SELECT string_agg(DISTINCT tablename, ',' ORDER BY tablename) FROM pg_policies
  WHERE schemaname = 'public'
    AND (coalesce(qual, '') LIKE '%app.current_tenant_id%' OR coalesce(with_check, '') LIKE '%app.current_tenant_id%')
    AND NOT (coalesce(qual, '') || coalesce(with_check, '')) LIKE '%kelta_pinned_tenant%'")"
name="every policy that reads the binding also reads the pin"
if [[ -z "$unpinned" ]]; then
  if [[ "$STACK" == "kn" ]]; then pass "$name"; else pass "$name (XPASS: upstream fixed; drop the xfail)"; fi
elif [[ "$STACK" == "kn" ]]; then
  fail "$name" "unpinned policies on: $unpinned"
else
  xfail "$name" "unpinned policies on: $unpinned (upstream bug, spec 02 C10)"
fi

finish
