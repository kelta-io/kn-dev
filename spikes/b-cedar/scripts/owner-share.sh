#!/usr/bin/env bash
# Owner scope + record shares: starts a throwaway Cerbos PDP and a throwaway PostgreSQL,
# runs `spike-b owner-share`, and removes both containers on any exit.
set -euo pipefail
cd "$(dirname "$0")/.."
CERBOS=kn-spike-b-cerbos
PG=kn-spike-b-pg
cleanup() { docker rm -f "$CERBOS" "$PG" >/dev/null 2>&1 || true; }
trap cleanup EXIT
cleanup
HASH=$(printf '%s' '$2y$05$9spStCKjVOpxOdn0NZO1d.oMAWklpC3pp8LcW6nzzN.81E6kfkqgy' | base64 -w0)
mkdir -p out
cat > out/cerbos-config.yaml <<CFG
server:
  httpListenAddr: ":3592"
  adminAPI:
    enabled: true
    adminCredentials:
      username: cerbos
      passwordHash: $HASH
storage:
  driver: sqlite3
  sqlite3:
    dsn: "file:/tmp/cerbos.sqlite?_fk=true"
telemetry:
  disabled: true
CFG
docker run -d --name "$CERBOS" -p 127.0.0.1::3592 -v "$PWD/out/cerbos-config.yaml:/config/config.yaml:ro" \
  ghcr.io/cerbos/cerbos:0.40.0 server --config=/config/config.yaml >/dev/null
# throwaway database, test-only password
docker run -d --name "$PG" -p 127.0.0.1::5432 -e POSTGRES_PASSWORD=spike postgres:15-alpine >/dev/null
CPORT=$(docker port "$CERBOS" 3592/tcp | head -1 | sed 's/.*://')
PPORT=$(docker port "$PG" 5432/tcp | head -1 | sed 's/.*://')
for _ in $(seq 1 60); do
  curl -sf "http://127.0.0.1:$CPORT/_cerbos/health" >/dev/null 2>&1 && docker exec "$PG" pg_isready -U postgres -h 127.0.0.1 >/dev/null 2>&1 && break
  sleep 1
done
curl -sf "http://127.0.0.1:$CPORT/_cerbos/health" >/dev/null
docker exec "$PG" pg_isready -U postgres -h 127.0.0.1 >/dev/null
./target/release/spike-b owner-share "http://127.0.0.1:$CPORT" "host=127.0.0.1 port=$PPORT user=postgres password=spike dbname=postgres"
