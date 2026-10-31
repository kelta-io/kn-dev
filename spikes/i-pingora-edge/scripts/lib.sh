# Shared helpers for the spike (i) load scripts. Source, do not run.
# Everything binds 127.0.0.1 on random free ports; every started process is killed on exit.
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
BIN=$ROOT/target/release
CLK_TCK=$(getconf CLK_TCK)
PIDS=()

cleanup() {
  for p in "${PIDS[@]:-}"; do [ -n "$p" ] && kill -9 "$p" 2>/dev/null || true; done
}
trap cleanup EXIT

free_port() {
  python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1])'
}

# new_run <name>: fresh run dir in $RUN
new_run() {
  RUN=$ROOT/out/tmp/$1
  rm -rf "$RUN"; mkdir -p "$RUN"
}

start_upstreams() {
  "$BIN/upstreams" --id up1 >"$RUN/up.json" 2>"$RUN/up.log" &
  UP_PID=$!; PIDS+=("$UP_PID")
  for _ in $(seq 100); do [ -s "$RUN/up.json" ] && break; sleep 0.05; done
  UP=$(jq -r .http "$RUN/up.json"); RAW=$(jq -r .raw "$RUN/up.json")
}

# write_configs <threads> <grace_s> <shutdown_timeout_s>
write_configs() {
  EDGE_PORT=$(free_port); HEALTH_PORT=$(free_port)
  EDGE=127.0.0.1:$EDGE_PORT; HEALTH=127.0.0.1:$HEALTH_PORT
  head -c 32 /dev/urandom >"$RUN/hs.key"
  openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out "$RUN/es.key" 2>/dev/null
  openssl pkey -in "$RUN/es.key" -pubout -out "$RUN/es.pub" 2>/dev/null
  jq -n --arg up "$UP" '{version:1, tenants:{acme:"t-acme-0001"}, routes:[
      {id:"worker", prefix:"/api/", upstream:$up, auth:"required"},
      {id:"public", prefix:"/api/public/", upstream:$up, auth:"public"},
      {id:"slow", prefix:"/api/slow", upstream:$up, auth:"public", read_timeout_ms:5000},
      {id:"sse", prefix:"/api/sse", upstream:$up, auth:"public", kind:"sse"},
      {id:"ws", prefix:"/ws/echo", upstream:$up, auth:"public", kind:"ws"}]}' >"$RUN/routes.json"
  jq -n --arg l "$EDGE" --arg h "$HEALTH" --arg r "$RUN/routes.json" \
     --arg hs "$(base64 -w0 "$RUN/hs.key")" --rawfile pem "$RUN/es.pub" \
     '{listen:$l, health_listen:$h, routes_file:$r, routes_poll_ms:250,
       trusted_proxies:[], proxy_protocol:false,
       jwt_keys:[{kid:"hs-1",alg:"HS256",secret_b64:$hs},{kid:"es-1",alg:"ES256",public_pem:$pem}]}' >"$RUN/edge.json"
  cat >"$RUN/pingora.yaml" <<EOF
---
version: 1
threads: $1
pid_file: $RUN/edge.pid
upgrade_sock: $RUN/upgrade.sock
grace_period_seconds: $2
graceful_shutdown_timeout_seconds: $3
EOF
  CLAIMS=$(jq -cn --argjson now "$(date +%s)" '{sub:"u-1",email:"alice@example.test",tenant_id:"t-acme-0001",groups:["a"],iat:$now,exp:($now+3600)}')
  HS_TOKEN=$("$BIN/mint" HS256 hs-1 "$RUN/hs.key" "$CLAIMS")
  ES_TOKEN=$("$BIN/mint" ES256 es-1 "$RUN/es.key" "$CLAIMS")
}

# start_edge [pingora args...] -> sets LAST_EDGE_PID
start_edge() {
  KN_EDGE_CONFIG=$RUN/edge.json RUST_LOG=${RUST_LOG:-info} \
    "$BIN/kn-edge-spike" -c "$RUN/pingora.yaml" "$@" 2>>"$RUN/edge.log" &
  LAST_EDGE_PID=$!; PIDS+=("$LAST_EDGE_PID")
}

wait_health() {
  for _ in $(seq 200); do
    curl -fsS "http://$HEALTH/healthz" >/dev/null 2>&1 && return 0; sleep 0.05
  done
  echo "edge not healthy" >&2; tail -20 "$RUN/edge.log" >&2; return 1
}

rss_kib() { awk '/^VmRSS:/{print $2}' "/proc/$1/status" 2>/dev/null || echo 0; }
hwm_kib() { awk '/^VmHWM:/{print $2}' "/proc/$1/status" 2>/dev/null || echo 0; }
# cpu_ticks <pid>: utime+stime in clock ticks
cpu_ticks() { awk '{print $14+$15}' "/proc/$1/stat" 2>/dev/null || echo 0; }
threads_of() { awk '/^Threads:/{print $2}' "/proc/$1/status" 2>/dev/null || echo 0; }
