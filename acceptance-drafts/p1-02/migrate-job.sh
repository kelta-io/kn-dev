#!/usr/bin/env bash
# P1.02 — the migrate job (spec: kn-dev/specs/p1/02-kn-db.md, R18–R21, R25, C8, C17).
#
# Draft for kn-acceptance `platform/`. Status: not yet run.
#
# Runs the stack's migrate job against its own, already migrated database and checks: it exits 0;
# a rerun adds no history rows and leaves the schema fingerprint unchanged; a wrong database
# password exits non-zero; a tampered checksum makes it fail (the checksum is restored right
# after); rows written before a run survive it; two concurrent runs both succeed without
# duplicate history rows. On the new stack it also checks that history goes to the kn table and
# Flyway history is untouched.
#
# Environment: lib.sh's connection variables (the admin inspects the catalog and history), plus
#   MIGRATE_CMD                required. Shell command that runs the migrate job once.
#   MIGRATE_BAD_PASSWORD_CMD   required. The same with a wrong database password.
#   HISTORY_TABLE              history table (today flyway_schema_history; new _kn_migrations_core).
#   HISTORY_KEY                column that orders history rows (today installed_rank; new version).
#   CHECKSUM_TYPE              SQL type of the checksum column (today integer; new bytea).
#   TAMPER_EXPR                SQL expression for a wrong checksum (today "checksum + 1";
#                              new "'\x00'::bytea").
#   MIGRATE_TIMEOUT            seconds per run (default 300).
# The probe role is not used here, but lib.sh requires PROBE_PASSWORD; any value works.
set -euo pipefail
shopt -s inherit_errexit
# shellcheck source=lib.sh
source "$(dirname "$0")/lib.sh"
MIGRATE_CMD="${MIGRATE_CMD:?set MIGRATE_CMD}"
MIGRATE_BAD_PASSWORD_CMD="${MIGRATE_BAD_PASSWORD_CMD:?set MIGRATE_BAD_PASSWORD_CMD}"
HISTORY_TABLE="${HISTORY_TABLE:?set HISTORY_TABLE}"
HISTORY_KEY="${HISTORY_KEY:?set HISTORY_KEY}"
CHECKSUM_TYPE="${CHECKSUM_TYPE:?set CHECKSUM_TYPE}"
TAMPER_EXPR="${TAMPER_EXPR:?set TAMPER_EXPR}"
MIGRATE_TIMEOUT="${MIGRATE_TIMEOUT:-300}"
WORK="$(mktemp -d)"

run_migrate() { # run_migrate <command> <log>; prints the exit code
  local rc=0
  timeout "$MIGRATE_TIMEOUT" bash -c "$1" >"$2" 2>&1 || rc=$?
  echo "$rc"
}

history_count() { admin_sql "SELECT count(*) FROM $HISTORY_TABLE"; }
duplicate_versions() {
  admin_sql "SELECT count(*) FROM (SELECT version FROM $HISTORY_TABLE WHERE version IS NOT NULL
             GROUP BY version HAVING count(*) > 1) d"
}
flyway_rows() {
  admin_sql "SELECT CASE WHEN to_regclass('flyway_schema_history') IS NULL THEN 'absent'
             ELSE (SELECT count(*)::text FROM flyway_schema_history) END"
}

# Schema fingerprint of `public`: columns, indexes, constraints and policies. Grants and data
# are left out on purpose.
fingerprint() {
  admin_sql "SELECT md5(string_agg(x, E'\n' ORDER BY x)) FROM (
      SELECT format('col %s.%s %s %s %s', table_name, column_name, data_type, is_nullable,
                    coalesce(column_default, '')) AS x
      FROM information_schema.columns WHERE table_schema = 'public'
    UNION ALL
      SELECT format('idx %s', indexdef) FROM pg_indexes WHERE schemaname = 'public'
    UNION ALL
      SELECT format('con %s %s %s', conrelid::regclass, conname, pg_get_constraintdef(oid))
      FROM pg_constraint WHERE connamespace = 'public'::regnamespace
    UNION ALL
      SELECT format('pol %s %s %s %s %s', tablename, policyname, cmd, coalesce(qual, ''),
                    coalesce(with_check, ''))
      FROM pg_policies WHERE schemaname = 'public') s"
}

echo "== migrate-job: STACK=$STACK HISTORY_TABLE=$HISTORY_TABLE"
flyway_before="$(flyway_rows)"

# --- R18: a run on the stack's database exits 0
rc="$(run_migrate "$MIGRATE_CMD" "$WORK/run1.log")"
if [[ "$rc" == "0" ]]; then
  pass "migrate exits 0"
else
  fail "migrate exits 0" "exit $rc; last lines: $(tail -n 3 "$WORK/run1.log" | tr '\n' '|')"
fi

# --- R25 (light): a row written before a run survives it
marker="$(new_uuid)"
admin_sql "INSERT INTO tenant (id, slug, name) VALUES ('$marker', 'acc-mig-$(rand_suffix)', 'acc-migrate')" >/dev/null
cleanup_marker() {
  admin_sql "DELETE FROM tenant WHERE id = '$marker'" >/dev/null 2>&1 || true
  rm -rf "$WORK"
}
trap cleanup_marker EXIT

# --- R20: a second run changes nothing
count_before="$(history_count)"; print_before="$(fingerprint)"
rc="$(run_migrate "$MIGRATE_CMD" "$WORK/run2.log")"
count_after="$(history_count)"; print_after="$(fingerprint)"
if [[ "$rc" == "0" && "$count_before" == "$count_after" && "$print_before" == "$print_after" ]]; then
  pass "second run adds no history rows and leaves the schema unchanged"
else
  fail "second run adds no history rows and leaves the schema unchanged" \
       "exit $rc, history $count_before -> $count_after, fingerprint changed: $([[ "$print_before" == "$print_after" ]] && echo no || echo yes)"
fi

survived="$(admin_sql "SELECT count(*) FROM tenant WHERE id = '$marker'")"
if [[ "$survived" == "1" ]]; then
  pass "rows written before migrate survive it"
else
  fail "rows written before migrate survive it" "marker tenant row count $survived"
fi

# --- R19: a wrong database password exits non-zero
rc="$(run_migrate "$MIGRATE_BAD_PASSWORD_CMD" "$WORK/bad-password.log")"
if [[ "$rc" != "0" && "$rc" != "124" ]]; then
  pass "bad database password exits non-zero (exit $rc)"
else
  fail "bad database password exits non-zero" "exit $rc"
fi

# --- R21: a tampered checksum makes migrate fail; restore it afterwards
key="$(admin_sql "SELECT $HISTORY_KEY FROM $HISTORY_TABLE WHERE success AND checksum IS NOT NULL
                  ORDER BY $HISTORY_KEY DESC LIMIT 1")"
original="$(admin_sql "SELECT checksum::text FROM $HISTORY_TABLE WHERE $HISTORY_KEY = '$key'")"
admin_sql "UPDATE $HISTORY_TABLE SET checksum = $TAMPER_EXPR WHERE $HISTORY_KEY = '$key'" >/dev/null
rc="$(run_migrate "$MIGRATE_CMD" "$WORK/tampered.log")"
admin_sql "UPDATE $HISTORY_TABLE SET checksum = '$original'::$CHECKSUM_TYPE WHERE $HISTORY_KEY = '$key'" >/dev/null
if [[ "$rc" != "0" && "$rc" != "124" ]]; then
  pass "tampered checksum makes migrate fail (exit $rc)"
else
  fail "tampered checksum makes migrate fail" "exit $rc"
fi
rc="$(run_migrate "$MIGRATE_CMD" "$WORK/restored.log")"
[[ "$rc" == "0" ]] || fail "migrate passes again after the checksum is restored" "exit $rc"

# --- C17: two concurrent runs both succeed and write no duplicate history
rc_a=0; rc_b=0
timeout "$MIGRATE_TIMEOUT" bash -c "$MIGRATE_CMD" >"$WORK/concurrent-a.log" 2>&1 & pid_a=$!
timeout "$MIGRATE_TIMEOUT" bash -c "$MIGRATE_CMD" >"$WORK/concurrent-b.log" 2>&1 & pid_b=$!
wait "$pid_a" || rc_a=$?
wait "$pid_b" || rc_b=$?
dups="$(duplicate_versions)"
if [[ "$rc_a" == "0" && "$rc_b" == "0" && "$dups" == "0" ]]; then
  pass "two concurrent runs both succeed with no duplicate history"
else
  fail "two concurrent runs both succeed with no duplicate history" "exits $rc_a/$rc_b, duplicate versions $dups"
fi

# --- C8 (new stack only): history in the kn table, Flyway history untouched
if [[ "$STACK" == "kn" ]]; then
  flyway_after="$(flyway_rows)"
  if [[ "$HISTORY_TABLE" == _kn_migrations_* && "$flyway_before" == "$flyway_after" ]]; then
    pass "history recorded in the kn table, Flyway history untouched ($flyway_after)"
  else
    fail "history recorded in the kn table, Flyway history untouched" "flyway $flyway_before -> $flyway_after"
  fi
else
  skip "history recorded in the kn table, Flyway history untouched" "new-stack only"
fi

finish
