# Shared helpers for the P1.02 SQL probes. Source it; do not run it.
#
# Connection (libpq variables, shared by every connection):
#   PGHOST, PGPORT (default 5432), PGDATABASE   the stack's control-plane database
#   ADMIN_USER, ADMIN_PASSWORD                  a superuser: plants and removes fixtures,
#                                               reads the catalog
#   PROBE_USER (default acc_probe), PROBE_PASSWORD
#                                               the probe role from provision-probe-role.sql:
#                                               NOSUPERUSER NOBYPASSRLS, no role default for
#                                               app.current_tenant_id, never pinned
#   STACK                                       "today" (default) or "kn"
#   PSQL_TIMEOUT                                seconds per psql call (default 30)
#
# Needs bash 4.4+, psql 15+.

: "${PGHOST:?set PGHOST}" "${PGDATABASE:?set PGDATABASE}"
: "${ADMIN_USER:?set ADMIN_USER}" "${ADMIN_PASSWORD:?set ADMIN_PASSWORD}"
: "${PROBE_PASSWORD:?set PROBE_PASSWORD}"
export PGHOST PGDATABASE
export PGPORT="${PGPORT:-5432}"
PROBE_USER="${PROBE_USER:-acc_probe}"
STACK="${STACK:-today}"
PSQL_TIMEOUT="${PSQL_TIMEOUT:-30}"
FAILURES=0

pass()  { printf 'PASS   %s\n' "$1"; }
fail()  { printf 'FAIL   %s: %s\n' "$1" "$2"; FAILURES=$((FAILURES + 1)); }
skip()  { printf 'SKIP   %s: %s\n' "$1" "$2"; }
# An expected failure: a known reference bug that a deliberate change fixes upstream.
xfail() { printf 'XFAIL  %s: %s\n' "$1" "$2"; }
finish() { exit $(( FAILURES == 0 ? 0 : 1 )); }

new_uuid() {
  if [[ -r /proc/sys/kernel/random/uuid ]]; then cat /proc/sys/kernel/random/uuid; else uuidgen | tr 'A-Z' 'a-z'; fi
}
rand_suffix() { new_uuid | tr -d '-' | cut -c1-10; }

_psql() { timeout "$PSQL_TIMEOUT" psql -X -q -A -t -v ON_ERROR_STOP=1 -v VERBOSITY=verbose "$@"; }

# admin_sql <sql>: runs as the superuser, prints rows.
admin_sql() { PGUSER="$ADMIN_USER" PGPASSWORD="$ADMIN_PASSWORD" _psql -c "$1"; }

# probe_script: runs stdin as the probe role in one session, prints rows (and errors on stderr).
probe_script() { PGUSER="$PROBE_USER" PGPASSWORD="$PROBE_PASSWORD" _psql "$@"; }

# as_tenant <tenant id> <sql>: one transaction bound to the tenant, rolled back; prints rows.
as_tenant() {
  probe_script -v tenant="$1" <<SQL
BEGIN;
SELECT set_config('app.current_tenant_id', :'tenant', true) AS bound \gset
$2
ROLLBACK;
SQL
}

# as_tenant_err <tenant id> <sql>: like as_tenant, but prints stderr and never fails the script.
as_tenant_err() { as_tenant "$1" "$2" 2>&1 >/dev/null || true; }

# Fixture: two fresh tenants A and B, each with a user, a non-system collection, a field and a
# collection version. Ids are random, so concurrent runs and reruns never collide.
plant_fixture() {
  T_A="$(new_uuid)"; T_B="$(new_uuid)"
  U_A="$(new_uuid)"; U_B="$(new_uuid)"
  C_A="$(new_uuid)"; C_B="$(new_uuid)"
  F_A="$(new_uuid)"; F_B="$(new_uuid)"
  V_A="$(new_uuid)"; V_B="$(new_uuid)"
  local s; s="$(rand_suffix)"
  admin_sql "
    INSERT INTO tenant (id, slug, name) VALUES
      ('$T_A', 'acc-rls-a-$s', 'acc-rls-a-$s'), ('$T_B', 'acc-rls-b-$s', 'acc-rls-b-$s');
    INSERT INTO platform_user (id, tenant_id, email) VALUES
      ('$U_A', '$T_A', 'probe-a-$s@example.invalid'), ('$U_B', '$T_B', 'probe-b-$s@example.invalid');
    INSERT INTO collection (id, name, tenant_id, system_collection, active) VALUES
      ('$C_A', 'accrlsa$s', '$T_A', false, false), ('$C_B', 'accrlsb$s', '$T_B', false, false);
    INSERT INTO field (id, collection_id, name, type, tenant_id) VALUES
      ('$F_A', '$C_A', 'label', 'STRING', '$T_A'), ('$F_B', '$C_B', 'label', 'STRING', '$T_B');
    INSERT INTO collection_version (id, collection_id, version) VALUES
      ('$V_A', '$C_A', 1), ('$V_B', '$C_B', 1);" >/dev/null
  trap remove_fixture EXIT
}

remove_fixture() {
  [[ -n "${T_A:-}" ]] || return 0
  admin_sql "
    DELETE FROM collection_version WHERE collection_id IN ('$C_A', '$C_B');
    DELETE FROM field WHERE collection_id IN ('$C_A', '$C_B');
    DELETE FROM collection WHERE id IN ('$C_A', '$C_B');
    DELETE FROM platform_user WHERE tenant_id IN ('$T_A', '$T_B');
    DELETE FROM tenant WHERE id IN ('$T_A', '$T_B');" >/dev/null 2>&1 || true
}

# One system collection id, or empty when the stack has none yet.
system_collection_id() {
  admin_sql "SELECT id FROM collection WHERE system_collection ORDER BY id LIMIT 1"
}

# Tables (by name) that hold tenant data: a tenant_id column, or reachable from one through
# ON DELETE CASCADE foreign keys. Same rule as the reference RowLevelSecurityIntegrationTest.
TENANT_DERIVED_CTE="
  WITH RECURSIVE tenant_derived(relid) AS (
      SELECT c.oid FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
      WHERE n.nspname = 'public' AND c.relkind = 'r'
        AND EXISTS (SELECT 1 FROM pg_attribute a WHERE a.attrelid = c.oid
                    AND a.attname = 'tenant_id' AND a.attnum > 0 AND NOT a.attisdropped)
    UNION
      SELECT con.conrelid FROM pg_constraint con JOIN tenant_derived td ON td.relid = con.confrelid
      WHERE con.contype = 'f' AND con.confdeltype = 'c' AND con.conrelid <> con.confrelid
  )"
