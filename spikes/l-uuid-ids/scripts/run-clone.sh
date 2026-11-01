#!/usr/bin/env bash
# Spike (l) production half: the run-all.sh conversion, on databases copied from a production
# clone instead of the synthetic template. Every output can hold real table names, so it goes to
# prod/ (gitignored); only the aggregates are copied into RESULT.md by hand.
#
#   KN_CLONE_ENV=<file exporting PGHOST/PGPORT/PGUSER/PGPASSWORD of a clone superuser> \
#   KN_SRC=<FILE_COPY of the clone's control-plane database> ./scripts/run-clone.sh
#   KN_RUNS="A:1 B:1"   # subset; default "A:1 B:1 A:2 B:2 Aplain:1"
#   KN_APPEND=1         # keep earlier runs' rows in prod/.work/*.tsv
#
# One-time preparation of $KN_SRC (skipped when schema `spike` exists): tenant schemas are
# renamed tn_001… (lib.sql, expect.sql and verify.sql select tenant schemas by that pattern), then
# lib.sql, bench-setup.sql and expect.sql are installed. There is no REINDEX or VACUUM: the copy
# keeps production's bloat, which the synthetic half could not reproduce.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
here="$root/scripts"
out="$root/prod"
work="$out/.work"
mkdir -p "$out" "$work"
trap 'rm -f "$work/sampling"' EXIT   # stops a sampler loop if a run fails
# shellcheck disable=SC1090
source "${KN_CLONE_ENV:?set KN_CLONE_ENV}"
src="${KN_SRC:?set KN_SRC}"
psqlc() { psql -X -v ON_ERROR_STOP=1 -q "$@"; }
export PGOPTIONS='-c client_min_messages=warning'

if [[ -z "$(psql -X -qAt -d "$src" -c "select 1 from pg_namespace where nspname = 'spike'")" ]]; then
  echo "== preparing $src"
  psqlc -d "$src" <<'SQL'
DO $$
DECLARE r record; i int := 0;
BEGIN
  FOR r IN SELECT n.nspname FROM pg_namespace n
           WHERE n.nspname NOT IN ('public', 'information_schema') AND n.nspname NOT LIKE 'pg\_%'
             AND EXISTS (SELECT 1 FROM pg_class c WHERE c.relnamespace = n.oid AND c.relkind = 'r')
           ORDER BY n.nspname
  LOOP
    i := i + 1;
    EXECUTE format('ALTER SCHEMA %I RENAME TO %I', r.nspname, 'tn_' || lpad(i::text, 3, '0'));
  END LOOP;
END $$;
SQL
  psqlc -d "$src" -f "$here/lib.sql"
  psqlc -d "$src" -f "$here/bench-setup.sql"
  # bench-setup.sql creates the login role kn_app with a fixed password; the RLS checks only
  # need SET ROLE, so it never logs in on a clone.
  psqlc -d "$src" -c "ALTER ROLE kn_app NOLOGIN PASSWORD NULL"
  psqlc -d "$src" -f "$here/expect.sql"
  psqlc -d "$src" -c "CHECKPOINT"
fi
# lib.sql is idempotent (CREATE … IF NOT EXISTS / OR REPLACE): re-apply so harness fixes reach a
# source prepared by an earlier run.
psqlc -d "$src" -f "$here/lib.sql"

{
  echo "# Clone host"
  echo
  echo "- Postgres: $(psql -X -qAt -d postgres -c 'select version()' | cut -d, -f1)"
  echo "- Settings: $(psql -X -qAt -d postgres -c "select string_agg(name || '=' || current_setting(name), ', ' order by name) from pg_settings where name in ('shared_buffers','maintenance_work_mem','work_mem','max_wal_size','checkpoint_timeout','max_parallel_maintenance_workers','wal_level','full_page_writes','wal_compression','synchronous_commit','archive_mode')")"
  echo "- Source: $(psql -X -qAt -d "$src" -c "select pg_size_pretty(pg_database_size('$src'))"), $(psql -X -qAt -d "$src" -c "select count(*) from pg_namespace where nspname like 'tn\_%'") tenant schemas"
} > "$out/host.md"

sample_start() {
  : > "$work/disk-$1.tsv"
  (
    while [[ -f "$work/sampling" ]]; do
      psql -X -d postgres -qAt -F $'\t' -c "select extract(epoch from clock_timestamp()), pg_database_size('kn_run'), (select sum(size) from pg_ls_waldir()), (select count(*) from pg_stat_activity where state = 'active' and datname is distinct from 'kn_run')" >> "$work/disk-$1.tsv" 2>/dev/null || true
      sleep 0.5
    done
  ) &
  sampler=$!
}

one_run() {
  local strat="$1" run="$2" label="$1-r$2" fk=notvalid proc
  case "$strat" in
    A) proc=convert_a ;;
    B) proc=convert_b ;;
    Aplain) proc=convert_a; fk=plain ;;
  esac
  echo "== $label: copy $src"
  psqlc -d postgres -c "DROP DATABASE IF EXISTS kn_run" -c "CREATE DATABASE kn_run TEMPLATE $src STRATEGY FILE_COPY"
  psql -X -d kn_run -qAt -c "select pg_database_size('kn_run')" > "$work/size0"
  touch "$work/sampling"; sample_start "$label"
  local l0 l1 l2 t0 t1 t2
  l0=$(psql -X -d kn_run -qAt -c "select pg_current_wal_lsn()"); t0=$EPOCHREALTIME
  echo "== $label: public"
  psqlc -d kn_run -c "CALL spike.$proc('$label', 'public', 'public', '$fk', 'rewrite')"
  l1=$(psql -X -d kn_run -qAt -c "select pg_current_wal_lsn()"); t1=$EPOCHREALTIME
  echo "== $label: tenant schemas"
  psqlc -d kn_run -c "CALL spike.$proc('$label', 'tenant', 'tn\\_%', '$fk', 'rewrite')"
  l2=$(psql -X -d kn_run -qAt -c "select pg_current_wal_lsn()"); t2=$EPOCHREALTIME
  rm -f "$work/sampling"; wait "$sampler" || true
  psql -X -d kn_run -qAt -F $'\t' -c "select '$label', round(($t1 - $t0)::numeric, 1), round(($t2 - $t1)::numeric, 1),
      round(('$l1'::pg_lsn - '$l0'::pg_lsn) / 1048576.0), round(('$l2'::pg_lsn - '$l1'::pg_lsn) / 1048576.0),
      $(cat "$work/size0")" >> "$work/totals.tsv"
  awk -v s0="$(cat "$work/size0")" -v l="$label" -F'\t' '
    {d = $2 - s0; if (d > m) m = d; if ($3 > w) w = $3; if (NR == 1) w0 = $3; if ($4 > a) a = $4}
    END {printf "%s\t%.0f\t%.0f\t%.0f\t%d\n", l, m / 1048576, w0 / 1048576, w / 1048576, a}' "$work/disk-$label.tsv" >> "$work/disk.tsv"
  psql -X -d kn_run -qAt -F $'\t' -c "select * from spike.step_log" >> "$work/steps.tsv"
  psqlc -d kn_run -c "ALTER TABLE spike.sample ALTER exec_id TYPE uuid USING exec_id::uuid, ALTER flow_id TYPE uuid USING flow_id::uuid, ALTER tenant_id TYPE uuid USING tenant_id::uuid" \
                  -c "ALTER TABLE spike.sample_step ALTER step_id TYPE uuid USING step_id::uuid" -c "ANALYZE spike.sample" -c "ANALYZE spike.sample_step"
  echo "== $label: verify"
  psql -X -d kn_run -v ON_ERROR_STOP=1 -qAt -f "$here/verify.sql" > "$out/verify-$label.txt" 2>&1 || true
  cat "$out/verify-$label.txt"
  psqlc -d postgres -c "DROP DATABASE kn_run"
}

[[ -n "${KN_APPEND:-}" ]] || { : > "$work/totals.tsv"; : > "$work/disk.tsv"; : > "$work/steps.tsv"; }
for spec in ${KN_RUNS:-A:1 B:1 A:2 B:2 Aplain:1}; do
  one_run "${spec%%:*}" "${spec##*:}"
done
echo "== done; outputs in $out"
