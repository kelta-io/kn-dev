#!/usr/bin/env bash
# P1.02 — the migrate job, `kn-core migrate` (spec: kn-dev/specs/p1/02-kn-db.md, R14, R15, R16,
# R20, C13, C19, "Migrate contract").
#
# Draft for kn-acceptance `platform/` (Kelta Next suite), Kelta Next only. Status: not yet run
# on a Kelta Next stack (see README.md).
#
# Runs the stack's migrate job (compose one-shot service `kn-migrate`) against the stack's own
# database. A fixture tenant is planted first, so when MIGRATE_CMD runs a newer release than the
# stack, run 1 is an upgrade and R20 checks the data across it.
#
# Cases:
#   migrate exits 0                                                          R14
#   second run adds no history rows and leaves the schema unchanged         R16
#   rows written before migrate survive it                                   R20
#   history recorded in _kn_migrations_core                                  C13
#   bad database password exits non-zero                                    R15
#   two concurrent runs both succeed with no duplicate history              C19
#
# C19 is meaningful only when both runs have migrations to apply, so with MIGRATE_FRESH_CMD set it
# races them on a new, empty database (created per the role contract, owned by kn_platform,
# dropped on exit) and compares the resulting history with the stack's. Without it, both runs go
# to the stack's up-to-date database, which only shows that neither fails.
#
# Environment: lib.sh's connection variables (the superuser reads the catalog and the history),
# plus
#   MIGRATE_CMD                required. Shell command that runs the migrate job once.
#   MIGRATE_BAD_PASSWORD_CMD   required. The same with a wrong database password.
#   MIGRATE_FRESH_CMD          optional. The same against the database named by $FRESH_DATABASE,
#                              which this script exports before running it.
#   MIGRATE_TIMEOUT            seconds per run (default 120).
# shellcheck disable=SC2317  # cleanup helpers run indirectly, through on_exit
set -euo pipefail
shopt -s inherit_errexit
# shellcheck source=lib.sh
source "$(dirname "$0")/lib.sh"
MIGRATE_CMD="${MIGRATE_CMD:?set MIGRATE_CMD}"
MIGRATE_BAD_PASSWORD_CMD="${MIGRATE_BAD_PASSWORD_CMD:?set MIGRATE_BAD_PASSWORD_CMD}"
MIGRATE_FRESH_CMD="${MIGRATE_FRESH_CMD:-}"
MIGRATE_TIMEOUT="${MIGRATE_TIMEOUT:-120}"
WORK="$(mktemp -d)"
remove_work() { rm -rf "$WORK"; }
on_exit remove_work

# run_migrate <command> <log>: prints the exit code (124 = timed out).
run_migrate() {
  local rc=0
  timeout "$MIGRATE_TIMEOUT" bash -c "$1" >"$2" 2>&1 || rc=$?
  echo "$rc"
}
last_lines() { tail -n 3 "$1" | tr '\n' '|'; }

# history_digest [psql args]: every sqlx history table (_kn_migrations_<repo>), one line each:
# "<table> <version>/<checksum>/<success>,...".
history_digest() {
  admin_script "$@" <<'SQL'
SELECT format($q$SELECT %L || ' ' || coalesce(string_agg(version || '/' || encode(checksum, 'hex')
                 || '/' || success, ',' ORDER BY version), '-') FROM %s$q$, c.relname, c.oid::regclass)
FROM pg_class c
WHERE c.relnamespace = 'public'::regnamespace AND c.relkind = 'r'
  AND c.relname LIKE '\_kn\_migrations\_%'
ORDER BY c.relname \gexec
SQL
}

# Schema fingerprint of every user schema: columns, constraints, indexes, policies, RLS flags,
# owners, table grants and functions. Data is left out.
fingerprint() {
  admin_script <<'SQL'
SELECT md5(string_agg(x, E'\n' ORDER BY x)) FROM (
    SELECT format('col %s.%s.%s %s %s %s', table_schema, table_name, column_name, data_type,
                  is_nullable, coalesce(column_default, '')) AS x
    FROM information_schema.columns
    WHERE table_schema NOT LIKE 'pg\_%' AND table_schema <> 'information_schema'
  UNION ALL
    SELECT format('con %s %s %s', conrelid::regclass, conname, pg_get_constraintdef(oid))
    FROM pg_constraint
    WHERE connamespace IN (SELECT oid FROM pg_namespace
                           WHERE nspname NOT LIKE 'pg\_%' AND nspname <> 'information_schema')
  UNION ALL
    SELECT format('idx %s', indexdef) FROM pg_indexes
    WHERE schemaname NOT LIKE 'pg\_%' AND schemaname <> 'information_schema'
  UNION ALL
    SELECT format('pol %s.%s %s %s %s %s %s %s', schemaname, tablename, policyname, permissive,
                  roles, cmd, coalesce(qual, ''), coalesce(with_check, ''))
    FROM pg_policies
  UNION ALL
    SELECT format('rel %s %s %s %s %s', c.oid::regclass, c.relkind, c.relrowsecurity,
                  c.relforcerowsecurity, pg_get_userbyid(c.relowner)) || ' ' || coalesce(c.relacl::text, '')
    FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
    WHERE c.relkind IN ('r', 'p', 'v', 'm', 'S')
      AND n.nspname NOT LIKE 'pg\_%' AND n.nspname <> 'information_schema'
  UNION ALL
    SELECT format('fn %s %s %s', p.oid::regprocedure, pg_get_userbyid(p.proowner),
                  md5(pg_get_functiondef(p.oid)))
    FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace
    WHERE p.prokind IN ('f', 'p')
      AND n.nspname NOT LIKE 'pg\_%' AND n.nspname <> 'information_schema'
      AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.classid = 'pg_proc'::regclass
                      AND d.objid = p.oid AND d.deptype = 'e')
) s;
SQL
}

tenant_row() { admin_sql "SELECT to_jsonb(t) FROM public.tenant t WHERE id = '$1'"; }

echo "== migrate-job"
require_stack

# R20 fixture: written before any run, read back after the last one.
plant_tenant MARKER
marker_before="$(tenant_row "$MARKER")"

# --- R14: a run exits 0
name="migrate exits 0"
rc="$(run_migrate "$MIGRATE_CMD" "$WORK/run1.log")"
if [[ "$rc" == "0" ]]; then
  pass "$name"
else
  fail "$name" "exit $rc; last lines: $(last_lines "$WORK/run1.log")"
fi

# --- R16: a second run changes nothing
name="second run adds no history rows and leaves the schema unchanged"
history_before="$(history_digest)"; print_before="$(fingerprint)"
rc="$(run_migrate "$MIGRATE_CMD" "$WORK/run2.log")"
history_after="$(history_digest)"; print_after="$(fingerprint)"
if [[ "$rc" == "0" && "$history_before" == "$history_after" && "$print_before" == "$print_after" ]]; then
  pass "$name"
else
  fail "$name" "exit $rc; history changed: $([[ "$history_before" == "$history_after" ]] && echo no || echo yes); schema changed: $([[ "$print_before" == "$print_after" ]] && echo no || echo yes)"
fi

# --- R20: rows written before migrate survive it (every value read back; an upgrade may add columns)
name="rows written before migrate survive it"
marker_after="$(tenant_row "$MARKER")"
kept="$(admin_sql "SELECT ($(sql_lit "${marker_after:-null}")::jsonb @> $(sql_lit "$marker_before")::jsonb)::text")"
if [[ -n "$marker_after" && "$kept" == "true" ]]; then
  pass "$name"
else
  fail "$name" "before: $marker_before; after: ${marker_after:-row missing}"
fi

# --- C13: sqlx history in _kn_migrations_core, numbered from 0001
name="history recorded in _kn_migrations_core"
tables="$(admin_sql "SELECT (to_regclass('public._kn_migrations_core') IS NOT NULL)::text || ' '
                     || (to_regclass('public._sqlx_migrations') IS NOT NULL)::text")"
if [[ "$tables" == "true false" ]]; then
  history="$(admin_sql "SELECT count(*) || ' ' || count(*) FILTER (WHERE NOT success) || ' '
                        || coalesce(min(version)::text, '-') FROM public._kn_migrations_core")"
  read -r rows failed first <<<"$history"
  if [[ "$rows" -gt 0 && "$failed" == "0" && "$first" == "1" ]]; then
    pass "$name" "$rows migrations"
  else
    fail "$name" "rows $rows, not successful $failed, lowest version $first (want > 0, 0, 1)"
  fi
else
  fail "$name" "_kn_migrations_core present / sqlx default _sqlx_migrations present = '$tables' (want 'true false')"
fi

# --- R15: a failure (here a wrong database password) exits non-zero
name="bad database password exits non-zero"
rc="$(run_migrate "$MIGRATE_BAD_PASSWORD_CMD" "$WORK/bad-password.log")"
if [[ "$rc" != "0" && "$rc" != "124" ]]; then
  pass "$name" "exit $rc"
else
  fail "$name" "exit $rc$([[ "$rc" == "124" ]] && echo ' (timed out)'); last lines: $(last_lines "$WORK/bad-password.log")"
fi

# --- C19: concurrent runs serialize on the advisory lock
name="two concurrent runs both succeed with no duplicate history"
race() { # race <command>: runs it twice at once; prints "<exit a> <exit b>"
  local rc_a=0 rc_b=0 pid_a pid_b
  timeout "$MIGRATE_TIMEOUT" bash -c "$1" >"$WORK/race-a.log" 2>&1 & pid_a=$!
  timeout "$MIGRATE_TIMEOUT" bash -c "$1" >"$WORK/race-b.log" 2>&1 & pid_b=$!
  wait "$pid_a" || rc_a=$?
  wait "$pid_b" || rc_b=$?
  echo "$rc_a $rc_b"
}
stack_history="$(history_digest)"
if [[ -n "$MIGRATE_FRESH_CMD" ]]; then
  FRESH_DATABASE="acc_migrate_$(rand_hex 5)"
  export FRESH_DATABASE
  drop_fresh() { admin_sql "DROP DATABASE IF EXISTS $FRESH_DATABASE WITH (FORCE)"; }
  on_exit drop_fresh
  admin_sql "CREATE DATABASE $FRESH_DATABASE OWNER kn_platform" >/dev/null
  read -r rc_a rc_b <<<"$(race "$MIGRATE_FRESH_CMD")"
  fresh_history="$(history_digest -d "$FRESH_DATABASE")"
  if [[ "$rc_a" == "0" && "$rc_b" == "0" && -n "$fresh_history" && "$fresh_history" == "$stack_history" ]]; then
    pass "$name" "fresh database; history matches the stack's"
  else
    fail "$name" "fresh database: exits $rc_a/$rc_b; history matches the stack's: $([[ -n "$fresh_history" && "$fresh_history" == "$stack_history" ]] && echo yes || echo no); last lines: $(last_lines "$WORK/race-a.log") $(last_lines "$WORK/race-b.log")"
  fi
else
  read -r rc_a rc_b <<<"$(race "$MIGRATE_CMD")"
  if [[ "$rc_a" == "0" && "$rc_b" == "0" && "$(history_digest)" == "$stack_history" ]]; then
    pass "$name" "up-to-date database only; set MIGRATE_FRESH_CMD to race on a fresh one"
  else
    fail "$name" "exits $rc_a/$rc_b; history changed: $([[ "$(history_digest)" == "$stack_history" ]] && echo no || echo yes)"
  fi
fi

finish
