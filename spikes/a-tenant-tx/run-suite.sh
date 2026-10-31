#!/usr/bin/env bash
# Spike (a) end to end: start Postgres 15 (and PgBouncer), run the whole suite directly and
# through PgBouncer in transaction mode, run the binding benchmark, and always remove the
# containers again (also on failure or Ctrl-C).
#
#   ./run-suite.sh                      # everything
#   KN_SKIP_PGBOUNCER=1 ./run-suite.sh  # direct only
#   KN_SKIP_BENCH=1 ./run-suite.sh      # no benchmark
#   KN_BENCH_N=10000                    # transactions per benchmark variant (default 10000)
set -euo pipefail
root="$(cd "$(dirname "$0")" && pwd)"
cd "$root"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-6}"
cargo="${CARGO:-$HOME/.cargo/bin/cargo}"
results="$root/results"
mkdir -p "$results"

cleanup() { "$root/scripts/pg-down.sh"; }
trap cleanup EXIT
trap 'exit 130' INT TERM

container_ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }

echo "== starting kn-spike-a-pg"
eval "$("$root/scripts/pg-up.sh")"
direct_url="$KN_TEST_DATABASE_URL"

echo "== suite, direct ($direct_url)"
"$cargo" test --workspace -- --test-threads=8 2>&1 | tee "$results/suite-direct.txt"

if [[ "${KN_SKIP_BENCH:-}" != 1 ]]; then
  echo "== benchmark, direct"
  # The container IP bypasses docker's userland port proxy, which adds ~100 µs per round trip.
  KN_BENCH_DATABASE_URL="postgres://kn_app:kn_app@$(container_ip kn-spike-a-pg):5432/kn_spike" \
  KN_BENCH_OUT="$results/bench-direct.md" \
    "$cargo" test --release -p kn-db --lib bench_binding_overhead -- --ignored --nocapture
fi

if [[ "${KN_SKIP_PGBOUNCER:-}" != 1 ]]; then
  echo "== starting kn-spike-a-pgb (PgBouncer, pool_mode=transaction)"
  eval "$("$root/scripts/pgb-up.sh")"
  echo "== suite, via PgBouncer ($KN_TEST_DATABASE_URL)"
  "$cargo" test --workspace -- --test-threads=8 2>&1 | tee "$results/suite-pgbouncer.txt"
  echo "== suite, via PgBouncer, sqlx statement cache off"
  KN_STATEMENT_CACHE=0 "$cargo" test --workspace -- --test-threads=8 2>&1 | tee "$results/suite-pgbouncer-nocache.txt"
  if [[ "${KN_SKIP_BENCH:-}" != 1 ]]; then
    echo "== benchmark, via PgBouncer"
    KN_BENCH_DATABASE_URL="postgres://kn_app:kn_app@$(container_ip kn-spike-a-pgb):6432/kn_spike" \
    KN_BENCH_OUT="$results/bench-pgbouncer.md" \
      "$cargo" test --release -p kn-db --lib bench_binding_overhead -- --ignored --nocapture
  fi
fi

echo "== all green; results in $results"
