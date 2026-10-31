#!/usr/bin/env bash
# Spike (k): pg_search vs tsvector. Full re-run, about 25 minutes on the shared host.
# Builds the image, starts kn-spike-k-pg, runs every step, writes out/, then removes the
# containers and the network (KN_KEEP=1 keeps them).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
cd "$here"
docker build -q -t kn-spike-k-pg:18.6-pgsearch-0.26.4 image/ >/dev/null
bash scripts/pg-up.sh
source scripts/lib.sh
bash scripts/relevance.sh                       # ~1 min   out/relevance.{txt,csv}
app_psql < sql/mt-setup.sql > out/mt-setup.txt  # ~3 min   1M rows, 1,000 tenants
app_psql < sql/mt-build.sql > out/cost-build.txt # ~2.5 min load + index builds + sizes
bash scripts/explain.sh > /dev/null             #          out/explain{,-summary}.txt
su_psql < sql/rls.sql > out/rls.txt 2>&1        #          out/rls.txt
su_psql < sql/mvcc.sql > out/mvcc.txt 2>&1      #          out/mvcc.txt
bash scripts/bench.sh                           # ~8 min   out/bench-*.txt
bash scripts/replication.sh                     # ~2 min   out/replication.txt
if [[ "${KN_KEEP:-0}" != 1 ]]; then bash scripts/pg-down.sh; fi
