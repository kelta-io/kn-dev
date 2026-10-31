#!/usr/bin/env bash
# Extra measurement: convert a clone with strategy A (public + tenant), then VACUUM (ANALYZE)
# the converted tables (timed) and re-run the non-RLS benchmarks. A table rewrite leaves the
# visibility map empty, so index-only scans fetch the heap until VACUUM runs; the main suite's
# "after" numbers were taken with ANALYZE only. Appends to results/bench.md and results/vacuum.md.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(dirname "$here")"
# shellcheck source=env.sh
source "$here/env.sh"
psqlc -d postgres -c "DROP DATABASE IF EXISTS kn_run" -c "CREATE DATABASE kn_run TEMPLATE kn_spike STRATEGY FILE_COPY"
psqlc -d kn_run -c "CALL spike.convert_a('A-vac', 'public', 'public', 'notvalid', 'rewrite')"
psqlc -d kn_run -c "CALL spike.convert_a('A-vac', 'tenant', 'tn\\_%', 'notvalid', 'rewrite')"
psqlc -d kn_run -c "ALTER TABLE spike.sample ALTER exec_id TYPE uuid USING exec_id::uuid, ALTER flow_id TYPE uuid USING flow_id::uuid, ALTER tenant_id TYPE uuid USING tenant_id::uuid" \
                -c "ALTER TABLE spike.sample_step ALTER step_id TYPE uuid USING step_id::uuid" -c "ANALYZE spike.sample" -c "ANALYZE spike.sample_step"
t0=$EPOCHREALTIME
psqlc -d kn_run -c "VACUUM (ANALYZE) public.flow_step_log, public.flow_execution, public.setup_audit_trail, public.record_version, public.kelta_migrations, public.security_audit_log"
t1=$EPOCHREALTIME
psqlc -d kn_run -c "VACUUM (ANALYZE)"
t2=$EPOCHREALTIME
{
  awk -v a="$t0" -v b="$t1" -v c="$t2" 'BEGIN {printf "VACUUM (ANALYZE) after strategy A: six biggest tables %.1f s; whole database afterwards %.1f s.\n", b - a, c - b}'
} > "$root/results/vacuum.md"
cat "$root/results/vacuum.md"
"$here/bench.sh" kn_run after-vacuum pk pk_step join join_actor page >> "$root/results/bench.md"
psqlc -d kn_run -v step=drop_bypass -f "$here/rls-single.sql" >/dev/null
"$here/bench.sh" kn_run after-vacuum-rewritten-single-policy rls_page rls_child >> "$root/results/bench.md"
psqlc -d postgres -c "DROP DATABASE kn_run"
