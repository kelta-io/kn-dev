#!/usr/bin/env bash
# Starts the spike's Postgres 15 container on a random free loopback port and prints
# `export` lines for the test suite. Idempotent: an existing container is replaced.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
name="${KN_PG_CONTAINER:-kn-spike-a-pg}"
net="${KN_SPIKE_NET:-kn-spike-a-net}"
# postgres:15 as pulled for the spike run (15.19); override with KN_PG_IMAGE.
image="${KN_PG_IMAGE:-postgres:15@sha256:baa22e6286bf832cb147b8bb5aa9d8bc999846d69c21d11bf63f58fbeed1fa48}"

docker rm -f "$name" >/dev/null 2>&1 || true
docker network inspect "$net" >/dev/null 2>&1 || docker network create "$net" >/dev/null
docker run -d --name "$name" --network "$net" \
  -e POSTGRES_PASSWORD=spike-superuser \
  -p 127.0.0.1::5432 \
  "$image" -c max_connections=300 >/dev/null

# The image restarts the server once after initdb; wait for the final server, not the init one.
ready=0
for _ in $(seq 1 120); do
  if docker logs "$name" 2>&1 | grep -q "PostgreSQL init process complete" \
     && docker exec "$name" pg_isready -U postgres -h 127.0.0.1 -q 2>/dev/null; then
    ready=1
    break
  fi
  sleep 0.5
done
[[ $ready == 1 ]] || { echo "postgres did not become ready" >&2; docker logs "$name" >&2; exit 1; }

docker exec -i "$name" psql -v ON_ERROR_STOP=1 -U postgres -h 127.0.0.1 -q < "$here/bootstrap.sql"

port="$(docker port "$name" 5432/tcp | head -1 | sed 's/.*://')"
echo "export KN_PG_PORT=$port"
echo "export KN_TEST_DATABASE_URL=postgres://kn_app:kn_app@127.0.0.1:$port/kn_spike"
