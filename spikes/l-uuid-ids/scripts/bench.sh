#!/usr/bin/env bash
# Latency benchmark: each script in scripts/bench/ runs 200 warm-up + N measured transactions
# (one client, container IP so docker's userland proxy is not in the path). Prints a markdown
# table row per script: p50 / p99 / mean in microseconds.
#   bench.sh <db> <label> [scripts...]
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=env.sh
source "$here/env.sh"
db="$1"; label="$2"; shift 2
scripts=("$@")
[[ ${#scripts[@]} -gt 0 ]] || scripts=(pk pk_step join join_actor page rls_page rls_child)
n="${KN_BENCH_N:-2000}"
work="$(dirname "$here")/.work"
mkdir -p "$work"
ip="$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$name")"
for s in "${scripts[@]}"; do
  user=postgres; pass=spike-superuser
  [[ $s == rls_* ]] && { user=kn_app; pass=kn_app; }
  tn="$n"; [[ -n "${KN_BENCH_N_OVERRIDE:-}" ]] && tn="$KN_BENCH_N_OVERRIDE"
  PGPASSWORD=$pass pgbench -h "$ip" -p 5432 -U "$user" -n -c 1 -j 1 -t 200 -f "$here/bench/$s.sql" "$db" >/dev/null 2>&1
  rm -f "$work"/pgb.*
  PGPASSWORD=$pass pgbench -h "$ip" -p 5432 -U "$user" -n -c 1 -j 1 -t "$tn" -f "$here/bench/$s.sql" -l --log-prefix="$work/pgb" "$db" >/dev/null 2>&1
  awk '{print $3}' "$work"/pgb.* | sort -n | awk -v s="$s" -v l="$label" '
    {v[NR] = $1; t += $1}
    END {p50 = v[int(NR * 0.50)]; p99 = v[int(NR * 0.99)]; printf "| %s | %s | %d | %d | %d | %d |\n", l, s, NR, p50, p99, t / NR}'
done
