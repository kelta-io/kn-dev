#!/usr/bin/env bash
# Spike (l) end to end: start Postgres 15 + pgvector, build the production-shaped template
# database, then for each strategy and run clone the template (FILE_COPY), convert public and
# tenant schemas, sample disk use, verify, and (first run of A) benchmark before/after.
# Always removes the container at the end (also on failure or Ctrl-C).
#
#   ./run-all.sh                 # everything (~25-40 min on the spike host)
#   KN_KEEP=1 ./run-all.sh       # keep the container afterwards
#   KN_SKIP_GEN=1 ./run-all.sh   # reuse a running container's kn_spike template
#   KN_RUNS="A:1 B:1"            # subset; default "A:1 B:1 A:2 B:2 Aplain:1"
set -euo pipefail
root="$(cd "$(dirname "$0")" && pwd)"
here="$root/scripts"
results="$root/results"
work="$root/.work"
mkdir -p "$results" "$work"

cleanup() { [[ "${KN_KEEP:-}" == 1 ]] || "$here/pg-down.sh"; }
trap cleanup EXIT
trap 'exit 130' INT TERM

if [[ "${KN_SKIP_GEN:-}" != 1 ]]; then
  echo "== starting kn-spike-l-pg"
  "$here/pg-up.sh"
fi
# shellcheck source=scripts/env.sh
source "$here/env.sh"
if [[ "${KN_SKIP_GEN:-}" != 1 ]]; then
  echo "== building template kn_spike"
  "$here/gen-data.sh" | tee "$work/gen.log"
fi

{
  echo "# Host"
  echo
  echo "- CPU: $(lscpu | sed -n 's/^Model name: *//p'), $(nproc) threads"
  echo "- RAM: $(free -g | awk '/Mem:/ {print $2}') GiB; Docker storage driver: $(docker info -f '{{.Driver}}' 2>/dev/null) on $(df -h /var/lib/docker | awk 'NR==2 {print $1}')"
  echo "- Postgres: $(psql -d postgres -qAt -c 'select version()' | cut -d, -f1); image pinned in scripts/pg-up.sh"
  echo "- Settings: $(psql -d postgres -qAt -c "select string_agg(name || '=' || current_setting(name), ', ' order by name) from pg_settings where name in ('shared_buffers','maintenance_work_mem','work_mem','max_wal_size','checkpoint_timeout','max_parallel_maintenance_workers','wal_level','full_page_writes','wal_compression','synchronous_commit')")"
} > "$results/host.md"

sample_start() {
  : > "$work/disk-$1.tsv"
  (
    while [[ -f "$work/sampling" ]]; do
      psql -d postgres -qAt -F $'\t' -c "select extract(epoch from clock_timestamp()), pg_database_size('kn_run'), (select sum(size) from pg_ls_waldir())" >> "$work/disk-$1.tsv" 2>/dev/null || true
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
  echo "== $label: clone template"
  psqlc -d postgres -c "DROP DATABASE IF EXISTS kn_run" -c "CREATE DATABASE kn_run TEMPLATE kn_spike STRATEGY FILE_COPY"
  local bench=0
  [[ "$label" == "A-r1" && "${KN_SKIP_BENCH:-}" != 1 ]] && bench=1
  if [[ $bench == 1 ]]; then
    echo "== $label: sizes + benchmark before"
    psql -d kn_run -q -f "$here/sizes.sql" > "$results/sizes-before.txt"
    psql -d kn_run -qAt -f "$here/explain.sql" > "$results/explain-before.txt" 2>&1 || true
    "$here/bench.sh" kn_run before > "$work/bench-before.md"
    # kn-db target policy shape (no admin_bypass), still varchar
    psqlc -d kn_run -v step=drop_bypass -f "$here/rls-single.sql" >/dev/null
    psql -d kn_run -qAt -f "$here/explain.sql" > "$results/explain-before-single.txt" 2>&1 || true
    "$here/bench.sh" kn_run before-single-policy rls_page rls_child >> "$work/bench-before.md"
    psqlc -d kn_run -v step=restore_bypass -f "$here/rls-single.sql" >/dev/null
  fi
  psql -d kn_run -qAt -c "select pg_database_size('kn_run')" > "$work/size0"
  touch "$work/sampling"; sample_start "$label"
  local l0 l1 l2 t0 t1 t2
  l0=$(psql -d kn_run -qAt -c "select pg_current_wal_lsn()"); t0=$EPOCHREALTIME
  echo "== $label: public"
  psqlc -d kn_run -c "CALL spike.$proc('$label', 'public', 'public', '$fk', 'rewrite')"
  l1=$(psql -d kn_run -qAt -c "select pg_current_wal_lsn()"); t1=$EPOCHREALTIME
  echo "== $label: tenant schemas"
  psqlc -d kn_run -c "CALL spike.$proc('$label', 'tenant', 'tn\\_%', '$fk', 'rewrite')"
  l2=$(psql -d kn_run -qAt -c "select pg_current_wal_lsn()"); t2=$EPOCHREALTIME
  rm -f "$work/sampling"; wait "$sampler" || true
  psql -d kn_run -qAt -F $'\t' -c "select '$label', round(($t1 - $t0)::numeric, 1), round(($t2 - $t1)::numeric, 1),
      round(('$l1'::pg_lsn - '$l0'::pg_lsn) / 1048576.0), round(('$l2'::pg_lsn - '$l1'::pg_lsn) / 1048576.0),
      $(cat "$work/size0")" >> "$work/totals.tsv"
  awk -v s0="$(cat "$work/size0")" -v l="$label" -F'\t' '
    {d = $2 - s0; if (d > m) m = d; if ($3 > w) w = $3; if (NR == 1) w0 = $3}
    END {printf "%s\t%.0f\t%.0f\t%.0f\n", l, m / 1048576, w0 / 1048576, w / 1048576}' "$work/disk-$label.tsv" >> "$work/disk.tsv"
  psql -d kn_run -qAt -F $'\t' -c "select * from spike.step_log" >> "$work/steps.tsv"
  # the benchmark sample keys follow the conversion
  psqlc -d kn_run -c "ALTER TABLE spike.sample ALTER exec_id TYPE uuid USING exec_id::uuid, ALTER flow_id TYPE uuid USING flow_id::uuid, ALTER tenant_id TYPE uuid USING tenant_id::uuid" \
                  -c "ALTER TABLE spike.sample_step ALTER step_id TYPE uuid USING step_id::uuid" -c "ANALYZE spike.sample" -c "ANALYZE spike.sample_step"
  echo "== $label: verify"
  psql -d kn_run -v ON_ERROR_STOP=1 -qAt -f "$here/verify.sql" > "$results/verify-$label.txt" 2>&1 || true
  cat "$results/verify-$label.txt"
  if [[ $bench == 1 ]]; then
    echo "== $label: sizes + benchmark after"
    psql -d kn_run -q -f "$here/sizes.sql" > "$results/sizes-after.txt"
    psql -d kn_run -qAt -f "$here/explain.sql" > "$results/explain-after.txt" 2>&1 || true
    "$here/bench.sh" kn_run after > "$work/bench-after.md"
    echo "== $label: naive policies (same text as today) for comparison"
    psqlc -d kn_run -f "$here/naive-policies.sql"
    psql -d kn_run -qAt -f "$here/explain.sql" > "$results/explain-after-naive.txt" 2>&1 || true
    KN_BENCH_N_OVERRIDE="${KN_BENCH_NAIVE_N:-1000}" "$here/bench.sh" kn_run after-naive-policy rls_page rls_child > "$work/bench-after-naive.md"
    psqlc -d kn_run -v step=drop_bypass -f "$here/rls-single.sql" >/dev/null
    psql -d kn_run -qAt -f "$here/explain.sql" > "$results/explain-after-naive-single.txt" 2>&1 || true
    KN_BENCH_N_OVERRIDE="${KN_BENCH_NAIVE_N:-1000}" "$here/bench.sh" kn_run after-naive-single-policy rls_page rls_child >> "$work/bench-after-naive.md"
    psqlc -d kn_run -v step=rewrite -f "$here/rls-single.sql" >/dev/null
    psql -d kn_run -qAt -f "$here/explain.sql" > "$results/explain-after-rewritten-single.txt" 2>&1 || true
    "$here/bench.sh" kn_run after-rewritten-single-policy rls_page rls_child >> "$work/bench-after-naive.md"
    {
      echo "| state | query | runs | p50 µs | p99 µs | mean µs |"
      echo "|---|---|---|---|---|---|"
      cat "$work/bench-before.md" "$work/bench-after.md" "$work/bench-after-naive.md"
    } > "$results/bench.md"
  fi
  psqlc -d postgres -c "DROP DATABASE kn_run"
}

: > "$work/totals.tsv"; : > "$work/disk.tsv"; : > "$work/steps.tsv"
for spec in ${KN_RUNS:-A:1 B:1 A:2 B:2 Aplain:1}; do
  one_run "${spec%%:*}" "${spec##*:}"
done

if [[ "${KN_SKIP_BENCH:-}" != 1 ]]; then
  echo "== extra: strategy A + VACUUM, benchmark again"
  "$here/after-vacuum.sh"
fi

cp "$work/steps.tsv" "$results/steps.tsv"
psql -d postgres -qAt -c "select 1" >/dev/null
"$here/summarize.sh" > "$results/summary.md"
cat "$results/summary.md"
echo "== done; results in $results"
