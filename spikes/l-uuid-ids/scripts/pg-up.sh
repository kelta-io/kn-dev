#!/usr/bin/env bash
# Starts the spike's Postgres 15 + pgvector container on a random free loopback port.
# Idempotent: an existing container of the same name is replaced. Data lives in the
# container's writable layer only (never in this directory).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
name="${KN_PG_CONTAINER:-kn-spike-l-pg}"
# pgvector/pgvector:pg15 as pulled for the spike run (2026-10-31, Postgres 15.19); override with KN_PG_IMAGE.
image="${KN_PG_IMAGE:-pgvector/pgvector@sha256:88164492558c9773a1e17a8305abaca7863e05b3d8bbcdb792774890a2047e06}"

docker rm -f "$name" >/dev/null 2>&1 || true
# Settings: generous WAL so no forced checkpoint lands in the middle of a measured step;
# maintenance_work_mem for index builds. Production CNPG settings are not known here.
docker run -d --name "$name" --shm-size=2g \
  -e POSTGRES_PASSWORD=spike-superuser \
  -p 127.0.0.1::5432 \
  "$image" \
  -c shared_buffers=4GB \
  -c maintenance_work_mem=1GB \
  -c work_mem=64MB \
  -c max_wal_size=64GB \
  -c checkpoint_timeout=60min \
  -c max_parallel_maintenance_workers=4 \
  -c max_locks_per_transaction=1024 \
  -c log_min_messages=warning >/dev/null

unset PGPORT
# shellcheck source=env.sh
source "$here/env.sh"
ready=0
for _ in $(seq 1 120); do
  if docker logs "$name" 2>&1 | grep -q "PostgreSQL init process complete" \
     && psql -d postgres -qAt -c "select 1" >/dev/null 2>&1; then
    ready=1
    break
  fi
  sleep 0.5
done
[[ $ready == 1 ]] || { echo "postgres did not become ready" >&2; docker logs "$name" >&2; exit 1; }
psql -d postgres -qAt -c "select version()"
