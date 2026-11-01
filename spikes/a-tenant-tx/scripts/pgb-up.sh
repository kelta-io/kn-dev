#!/usr/bin/env bash
# Starts PgBouncer in transaction-pooling mode in front of kn-spike-a-pg (same docker network)
# on a random free loopback port; prints the export line for the suite.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
name="${KN_PGB_CONTAINER:-kn-spike-a-pgb}"
net="${KN_SPIKE_NET:-kn-spike-a-net}"
# PgBouncer 1.26.1; override with KN_PGB_IMAGE.
image="${KN_PGB_IMAGE:-edoburu/pgbouncer@sha256:8638aa563607256d3c7440437534195f1066a92b68015d89ae9d6b935b444a6d}"

docker rm -f "$name" >/dev/null 2>&1 || true
# Copy the config in (no bind mount: the image runs as uid 70 and the checkout may not be readable).
docker create --name "$name" --network "$net" -p 127.0.0.1::6432 \
  --entrypoint pgbouncer "$image" /etc/pgbouncer/pgbouncer.ini >/dev/null
docker cp "$here/pgbouncer.ini" "$name:/etc/pgbouncer/pgbouncer.ini"
docker cp "$here/userlist.txt" "$name:/etc/pgbouncer/userlist.txt"
docker start "$name" >/dev/null

port="$(docker port "$name" 6432/tcp | head -1 | sed 's/.*://')"
for _ in $(seq 1 60); do
  if docker exec kn-spike-a-pg psql "postgres://kn_app:kn_app@$name:6432/kn_spike" -tAc 'select 1' >/dev/null 2>&1; then
    echo "export KN_PGB_PORT=$port"
    echo "export KN_TEST_DATABASE_URL=postgres://kn_app:kn_app@127.0.0.1:$port/kn_spike"
    echo "export KN_BEHIND_PGBOUNCER=1"
    exit 0
  fi
  sleep 0.5
done
echo "pgbouncer did not become ready" >&2
docker logs "$name" >&2
exit 1
