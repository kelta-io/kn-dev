#!/usr/bin/env bash
# Starts a throwaway Cerbos PDP (sqlite in-memory store + admin API, the same shape as
# CerbosGeneratedPolicyIT), pushes the oracle's policies, records its decision for every
# decision-table row, and removes the container on any exit.
# Usage: scripts/cerbos-table.sh [cerbos-version] [extra spike-b subcommand...]
set -euo pipefail
cd "$(dirname "$0")/.."
VERSION="${1:-0.40.0}"
shift || true
NAME=kn-spike-b-cerbos
cleanup() { docker logs "$NAME" > "out/cerbos-$VERSION.log" 2>&1 || true; docker rm -f "$NAME" >/dev/null 2>&1 || true; }
trap cleanup EXIT
docker rm -f "$NAME" >/dev/null 2>&1 || true
# bcrypt("cerbosAdmin") from CerbosGeneratedPolicyIT — test-only credential, throwaway container
HASH=$(printf '%s' '$2y$05$9spStCKjVOpxOdn0NZO1d.oMAWklpC3pp8LcW6nzzN.81E6kfkqgy' | base64 -w0)
mkdir -p out
cat > out/cerbos-config.yaml <<CFG
server:
  httpListenAddr: ":3592"
  grpcListenAddr: ":3593"
  adminAPI:
    enabled: true
    adminCredentials:
      username: cerbos
      passwordHash: $HASH
storage:
  driver: sqlite3
  sqlite3:
    # file-backed: ":memory:" gives every new pooled connection an empty database
    # ("no such table: policy" under load)
    dsn: "file:/tmp/cerbos.sqlite?_fk=true"
telemetry:
  disabled: true
CFG
docker run -d --name "$NAME" -p 127.0.0.1::3592 \
  -v "$PWD/out/cerbos-config.yaml:/config/config.yaml:ro" \
  "ghcr.io/cerbos/cerbos:$VERSION" server --config=/config/config.yaml >/dev/null
PORT=$(docker port "$NAME" 3592/tcp | head -1 | sed 's/.*://')
URL="http://127.0.0.1:$PORT"
for _ in $(seq 1 60); do
  curl -sf "$URL/_cerbos/health" >/dev/null 2>&1 && break
  sleep 1
done
curl -sf "$URL/_cerbos/health" >/dev/null
echo "cerbos $VERSION at $URL"
SUFFIX=""
[ "$VERSION" != "0.40.0" ] && SUFFIX="-$VERSION"
KN_CERBOS_VERSION="$SUFFIX" ./target/release/spike-b cerbos-table "$URL"
for cmd in "$@"; do
  ./target/release/spike-b "$cmd" "$URL"
done
