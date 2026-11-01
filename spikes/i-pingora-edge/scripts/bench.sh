#!/usr/bin/env bash
# Added latency (direct vs through the edge), edge CPU per request, throughput, and RSS with
# long-lived WebSocket + SSE connections. Release build, edge on 4 threads. ~90 s total.
# Output: out/bench.json (one JSON object per line) + a summary on stdout.
source "$(dirname "$0")/lib.sh"
ulimit -n 65536

new_run bench
start_upstreams
write_configs 4 1 1
start_edge
EDGE_PID=$LAST_EDGE_PID
wait_health
OUT=$ROOT/out/bench.json; : >"$OUT"
sleep 1
echo "{\"case\":\"idle\",\"edge_rss_kib\":$(rss_kib "$EDGE_PID"),\"edge_threads\":$(threads_of "$EDGE_PID")}" | tee -a "$OUT"

# run <case> <loadgen args...>: records edge + upstream CPU and edge RSS around the run
run() {
  local name=$1; shift
  local e0 u0 t0 e1 u1 t1 peak=0 res
  e0=$(cpu_ticks "$EDGE_PID"); u0=$(cpu_ticks "$UP_PID"); t0=$(date +%s.%N)
  "$BIN/spike-i-load" "$@" >"$RUN/$name.json" &
  local lp=$!
  while kill -0 $lp 2>/dev/null; do
    local r; r=$(rss_kib "$EDGE_PID"); [ "$r" -gt "$peak" ] && peak=$r; sleep 0.25
  done
  wait $lp
  e1=$(cpu_ticks "$EDGE_PID"); u1=$(cpu_ticks "$UP_PID"); t1=$(date +%s.%N)
  res=$(jq -c --arg n "$name" --argjson et $((e1 - e0)) --argjson ut $((u1 - u0)) \
      --argjson hz "$CLK_TCK" --argjson wall "$(echo "$t1 - $t0" | bc)" --argjson peak "$peak" \
      '{case:$n, http:.http, ws:.ws, sse:.sse,
        edge_cpu_s:($et/$hz), upstream_cpu_s:($ut/$hz), wall_s:$wall,
        edge_cpu_cores:(($et/$hz)/$wall),
        edge_cpu_us_per_req:(if .http.ok > 0 then ($et/$hz)*1e6/.http.ok else null end),
        edge_peak_rss_kib:$peak}' "$RUN/$name.json")
  echo "$res" | tee -a "$OUT"
}

P="--conns 32 --close-every 0 --rps 5000 --duration-s 10"
run direct-5k        --target "$UP"   --path /api/public/x $P
run edge-public-5k   --target "$EDGE" --path /acme/api/public/x $P
run edge-hs256-5k    --target "$EDGE" --path /acme/api/things --auth "$HS_TOKEN" $P
run edge-es256-5k    --target "$EDGE" --path /acme/api/things --auth "$ES_TOKEN" $P
T="--conns 64 --close-every 0 --duration-s 5"
run direct-max       --target "$UP"   --path /api/public/x $T
run edge-max         --target "$EDGE" --path /acme/api/public/x $T
run edge-newconn-2k  --target "$EDGE" --path /acme/api/public/x --conns 16 --close-every 1 --rps 2000 --duration-s 5
run edge-longlived   --target "$EDGE" --path /acme/api/public/x --conns 16 --close-every 0 --rps 2000 \
                     --ws 2000 --ws-interval-ms 1000 --sse 500 --duration-s 15
sleep 1
echo "{\"case\":\"after\",\"edge_rss_kib\":$(rss_kib "$EDGE_PID"),\"edge_hwm_kib\":$(hwm_kib "$EDGE_PID")}" | tee -a "$OUT"
