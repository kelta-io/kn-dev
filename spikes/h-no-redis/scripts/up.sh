#!/usr/bin/env bash
# Starts the spike's NATS (JetStream, file store) container on a random free loopback port
# (never 4222) and prints `export` lines. Idempotent: an existing container is replaced. The
# host ports are chosen here and pinned, so `docker start` after a `docker kill` keeps them.
#   KN_NATS_IMAGE=nats:2.11-alpine scripts/up.sh   # per-key TTL probe
set -euo pipefail
name="${KN_NATS_CONTAINER:-kn-spike-h-nats}"
image="${KN_NATS_IMAGE:-nats:2.10-alpine@sha256:b83efabe3e7def1e0a4a31ec6e078999bb17c80363f881df35edc70fcb6bb927}"

free_port() {
  python3 -I -c '
import socket
while True:
    s = socket.socket(); s.bind(("127.0.0.1", 0)); p = s.getsockname()[1]; s.close()
    if p not in (4222, 8222, 6222):
        print(p); break'
}

docker rm -f -v "$name" >/dev/null 2>&1 || true
port="$(free_port)"; mon="$(free_port)"
docker run -d --name "$name" --memory 512m \
  -p "127.0.0.1:$port:4222" -p "127.0.0.1:$mon:8222" \
  "$image" -js -sd /data -m 8222 >/dev/null
for _ in $(seq 1 60); do
  curl -sf "http://127.0.0.1:$mon/healthz?js-enabled-only=true" >/dev/null 2>&1 && break
  sleep 0.5
done
echo "export KN_NATS_PORT=$port"
echo "export KN_NATS_MON_PORT=$mon"
echo "export KN_NATS_URL=nats://127.0.0.1:$port"
