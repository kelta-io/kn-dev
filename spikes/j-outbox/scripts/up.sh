#!/usr/bin/env bash
# Starts the spike's Postgres 15 and NATS 2.10 (JetStream) containers on random free loopback
# ports (never 5432/4222) and prints `export` lines. Idempotent: existing containers are replaced.
# Host ports are chosen here and pinned, so `docker start` after a `docker kill` keeps them.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
pg="${KN_PG_CONTAINER:-kn-spike-j-pg}"
nats="${KN_NATS_CONTAINER:-kn-spike-j-nats}"
pg_image="${KN_PG_IMAGE:-postgres:15@sha256:baa22e6286bf832cb147b8bb5aa9d8bc999846d69c21d11bf63f58fbeed1fa48}"
nats_image="${KN_NATS_IMAGE:-nats:2.10-alpine@sha256:b83efabe3e7def1e0a4a31ec6e078999bb17c80363f881df35edc70fcb6bb927}"

free_port() {
  python3 -I -c '
import socket
while True:
    s = socket.socket(); s.bind(("127.0.0.1", 0)); p = s.getsockname()[1]; s.close()
    if p not in (5432, 4222, 8222, 6222):
        print(p); break'
}

docker rm -f -v "$pg" "$nats" >/dev/null 2>&1 || true
pg_port="$(free_port)"; nats_port="$(free_port)"; mon_port="$(free_port)"

docker run -d --name "$pg" --memory 1g \
  -e POSTGRES_PASSWORD=spike-superuser \
  -p "127.0.0.1:$pg_port:5432" \
  "$pg_image" \
  -c shared_buffers=256MB -c max_connections=200 \
  -c autovacuum_naptime="${KN_PG_NAPTIME:-10s}" \
  -c log_autovacuum_min_duration=0 >/dev/null

docker run -d --name "$nats" --memory 512m \
  -p "127.0.0.1:$nats_port:4222" -p "127.0.0.1:$mon_port:8222" \
  "$nats_image" -js -sd /data -m 8222 >/dev/null

ready=0
for _ in $(seq 1 120); do
  if docker logs "$pg" 2>&1 | grep -q "PostgreSQL init process complete" \
     && docker exec "$pg" pg_isready -U postgres -h 127.0.0.1 -q 2>/dev/null; then
    ready=1; break
  fi
  sleep 0.5
done
[[ $ready == 1 ]] || { echo "postgres did not become ready" >&2; docker logs "$pg" >&2; exit 1; }
docker exec -i "$pg" psql -v ON_ERROR_STOP=1 -U postgres -h 127.0.0.1 -q < "$here/bootstrap.sql"

for _ in $(seq 1 60); do
  curl -sf "http://127.0.0.1:$mon_port/healthz?js-enabled-only=true" >/dev/null 2>&1 && break
  sleep 0.5
done

echo "export KN_PG_PORT=$pg_port"
echo "export KN_NATS_PORT=$nats_port"
echo "export KN_NATS_MON_PORT=$mon_port"
echo "export KN_DATABASE_URL=postgres://kn_app:kn_app@127.0.0.1:$pg_port/kn_spike"
echo "export KN_NATS_URL=nats://127.0.0.1:$nats_port"
