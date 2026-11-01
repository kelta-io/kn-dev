#!/usr/bin/env bash
# Prod-clone half: the policies production's PDP actually holds. Starts Cerbos (default
# 0.42.0, the version production runs) on the clone's `cerbos` policy store (PostgreSQL driver,
# read-only role, host network so it reaches the 127.0.0.1 port-forward), and records its
# decision for every row of the prod decision table without pushing anything
# (-> $KN_SPIKE_OUT/table-store.jsonl), then exports the stored policies of the fixture tenants
# (-> $KN_SPIKE_OUT/store-policies/). Removes the container on any exit.
# Needs the clone's libpq env (PGHOST/PGPORT/PGUSER/PGPASSWORD); PGPASSWORD reaches the
# container as an environment variable only (pgx reads it), never a file.
set -euo pipefail
cd "$(dirname "$0")/.."
VERSION="${1:-0.42.0}"
NAME=${KN_CERBOS_NAME:-kn-spike-b-prod-store}
OUT=${KN_SPIKE_OUT:-prod/out}
PORT=${KN_CERBOS_PORT:-39592}
case "${PGHOST:-}" in 127.0.0.1|localhost) ;; *) echo "refusing: PGHOST must be the local clone port-forward" >&2; exit 2 ;; esac
D="timeout 120 docker"
cleanup() { $D logs "$NAME" > "$OUT/cerbos-store-$VERSION.log" 2>&1 || true; $D rm -f "$NAME" >/dev/null 2>&1 || true; }
trap cleanup EXIT
$D rm -f "$NAME" >/dev/null 2>&1 || true
HASH=$(printf '%s' '$2y$05$9spStCKjVOpxOdn0NZO1d.oMAWklpC3pp8LcW6nzzN.81E6kfkqgy' | base64 -w0)
mkdir -p "$OUT"
cat > "$OUT/cerbos-store-config.yaml" <<CFG
server:
  httpListenAddr: "127.0.0.1:$PORT"
  grpcListenAddr: "127.0.0.1:$((PORT + 1))"
  adminAPI:
    enabled: true
    adminCredentials:
      username: cerbos
      passwordHash: $HASH
storage:
  driver: postgres
  postgres:
    url: "postgres://$PGUSER@$PGHOST:$PGPORT/cerbos?sslmode=disable&search_path=cerbos"
telemetry:
  disabled: true
CFG
$D run -d --name "$NAME" --network host -e PGPASSWORD \
  -v "$PWD/$OUT/cerbos-store-config.yaml:/config/config.yaml:ro" \
  "ghcr.io/cerbos/cerbos:$VERSION" server --config=/config/config.yaml >/dev/null
URL="http://127.0.0.1:$PORT"
for _ in $(seq 1 60); do
  curl -sf "$URL/_cerbos/health" >/dev/null 2>&1 && break
  sleep 1
done
curl -sf "$URL/_cerbos/health" >/dev/null
echo "cerbos $VERSION on the clone's policy store at $URL"
KN_SPIKE_OUT="$OUT" KN_SPIKE_MATRIX=prod KN_SPIKE_NO_PUSH=1 KN_CERBOS_VERSION=-store ./target/release/spike-b cerbos-table "$URL"
KN_SPIKE_OUT="$OUT" ./target/release/spike-b store-export "$URL"
