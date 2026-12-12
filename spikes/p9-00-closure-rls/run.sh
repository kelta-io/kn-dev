#!/usr/bin/env bash
# Spike p9/00: reproduces RESULT.md from a clean checkout (spec §2.8).
#
#   spikes/p9-00-closure-rls/run.sh [correctness|bench|bench3|bench2|all]   (default all)
#
# Two test clusters in turn (scripts/test-db.sh's cluster ends itself after 2 h): one for the
# correctness cases, direct and through PgBouncer, then a fresh one for the timing runs. Cargo
# runs at -j 2. The form chosen by round 1 is passed to round 2 as P9_REACH/P9_FAST (defaults
# below are RESULT.md's); K as P9_K.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
cd "$here"
export KN_TEST_DB_KEY=p9-00-closure-rls
export P9_REACH=${P9_REACH:-E2} P9_FAST=${P9_FAST:-F1} P9_K=${P9_K:-2048}
what=${1:-all}

cargo build --release -j 2 --bins --tests

up() { eval "$("$root/scripts/test-db.sh" up)"; }
down() { "$root/scripts/test-db.sh" down; }
trap down EXIT

if [ "$what" = correctness ] || [ "$what" = all ]; then
  up
  ./target/release/load p9_correct 100000 20000
  # R1–R6, R9, R10, R14–R16 and R13, direct then through PgBouncer.
  cargo test --release -j 2 --test correctness --test pgbouncer -- --test-threads=1
  P9_BOUNCER=1 cargo test --release -j 2 --test correctness -- --test-threads=1
  # R7, R11, R12, then the 10-minute stress (R8), direct then R7/R11/R12 through PgBouncer.
  cargo test --release -j 2 --test moves -- --test-threads=1 --include-ignored --nocapture
  P9_BOUNCER=1 cargo test --release -j 2 --test moves -- --test-threads=1
  # The same cases with C10's root role (F2), direct.
  P9_FAST=F2 cargo test --release -j 2 --test correctness --test moves -- --test-threads=1
  down
fi

# The timing runs, in two clusters (each ends itself after 2 h).
if [ "$what" = bench ] || [ "$what" = all ]; then
  up
  ./target/release/load p9_bench 1000000 200000
  ./target/release/bench settings
  ./target/release/bench round1 E2F1 E4F1
  P9_CFGS=B,PA2 P9_MIN_SAMPLES=20 P9_CELL_SECS=15 \
    ./target/release/bench round2 "$P9_REACH" F1 "$P9_K"
  down
fi
# Round 3 (RESULT.md): C8 (P9_UNPREPARED), C9 (P9_BYID=none) and C10 (P9_FAST=F2), ~25 min.
if [ "$what" = bench3 ] || [ "$what" = all ]; then
  up
  ./target/release/load p9_bench 1000000 200000
  P9_FAST=F2 P9_UNPREPARED=1 P9_BYID=none P9_TAG=r3 P9_CFGS=B,PA2 P9_MIN_SAMPLES=20 \
    P9_CELL_SECS=15 ./target/release/bench round2 "$P9_REACH" F2 "$P9_K"
  down
fi
if [ "$what" = bench2 ] || [ "$what" = all ]; then
  up
  ./target/release/load p9_bench 1000000 200000
  # The final shape (RESULT.md → The shape the slices build): C8, C9 and C10 (F2).
  export P9_UNPREPARED=1 P9_BYID=none
  ./target/release/bench binding "$P9_REACH" F2
  P9_SAMPLES=200 P9_MIN_SAMPLES=20 P9_CELL_SECS=10 \
    ./target/release/bench ksweep "$P9_REACH" F2 0 64 2048 10000
  ./target/release/bench q9 "$P9_REACH" F2 "$P9_K"
  down
fi
