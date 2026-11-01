#!/usr/bin/env bash
# Prod-clone half, item 12: owner scope + record shares on real users, records and shares
# (prod/owner/*.json from scripts/prod-extract.py). Starts a throwaway Cerbos PDP and a throwaway
# PostgreSQL, runs `spike-b prod-owner-share`, and removes both containers on any exit.
set -euo pipefail
cd "$(dirname "$0")/.."
OUT=${KN_SPIKE_OUT:-prod/out}
CERBOS=kn-spike-b-prod-os-cerbos
PG=kn-spike-b-prod-os-pg
D="timeout 120 docker"
cleanup() { $D rm -f "$CERBOS" "$PG" >/dev/null 2>&1 || true; }
trap cleanup EXIT
cleanup
HASH=$(printf '%s' '$2y$05$9spStCKjVOpxOdn0NZO1d.oMAWklpC3pp8LcW6nzzN.81E6kfkqgy' | base64 -w0)
mkdir -p "$OUT"
cat > "$OUT/cerbos-os-config.yaml" <<CFG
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
$D run -d --name "$CERBOS" -p 127.0.0.1::3592 -v "$PWD/$OUT/cerbos-os-config.yaml:/config/config.yaml:ro" \
  ghcr.io/cerbos/cerbos:0.40.0 server --config=/config/config.yaml >/dev/null
# throwaway database, test-only password
$D run -d --name "$PG" -p 127.0.0.1::5432 -e POSTGRES_PASSWORD=spike postgres:15-alpine >/dev/null
CPORT=$($D port "$CERBOS" 3592/tcp | head -1 | sed 's/.*://')
PPORT=$($D port "$PG" 5432/tcp | head -1 | sed 's/.*://')
for _ in $(seq 1 60); do
  curl -sf "http://127.0.0.1:$CPORT/_cerbos/health" >/dev/null 2>&1 && $D exec "$PG" pg_isready -U postgres -h 127.0.0.1 >/dev/null 2>&1 && break
  sleep 1
done
curl -sf "http://127.0.0.1:$CPORT/_cerbos/health" >/dev/null
$D exec "$PG" pg_isready -U postgres -h 127.0.0.1 >/dev/null
KN_SPIKE_OUT="$OUT" ./target/release/spike-b prod-owner-share "http://127.0.0.1:$CPORT" \
  "host=127.0.0.1 port=$PPORT user=postgres password=spike dbname=postgres" prod/owner
