#!/usr/bin/env bash
# Graceful reload under load.
#   upgrade : Pingora graceful upgrade (new process with -u receives the listening fds over
#             the upgrade socket, old process gets SIGQUIT). Two upgrades in one 30 s run.
#   restart : naive restart for comparison (SIGTERM old, start new without fd transfer).
#   baseline: same load, no reload.
# Load: 4000 req/s short GETs on 32 workers (half keep-alive, half new connection per request),
# every 300th request a 1.5 s slow request (in flight across the reload), 200 WebSocket clients
# (echo every 250 ms) and 200 SSE readers (event every 200 ms).
# Output: out/reload-<mode>.json + out/reload-<mode>-conns.tsv (per-pid downstream connections).
source "$(dirname "$0")/lib.sh"
ulimit -n 65536
MODE=${1:-upgrade}
DURATION=30

new_run "reload-$MODE"
start_upstreams
write_configs 4 5 3
start_edge
PID_A=$LAST_EDGE_PID
wait_health

"$BIN/spike-i-load" --target "$EDGE" --path /acme/api/public/x --duration-s $DURATION \
  --conns 32 --close-every 2 --rps 4000 --slow-every 300 \
  --ws 200 --ws-interval-ms 250 --sse 200 >"$RUN/load.json" &
LOAD=$!
T0=$(date +%s.%N)
rel() { echo "$(date +%s.%N) - $T0" | bc; }

# per-pid established downstream connections, every 0.5 s
(
  while kill -0 $LOAD 2>/dev/null; do
    line="$(rel)"
    for p in $(pgrep -f "kn-edge-spike -c $RUN/pingora.yaml" || true); do
      n=$(ss -Htnp state established "( sport = :$EDGE_PORT )" 2>/dev/null | grep -c "pid=$p," || true)
      line="$line\t$p:$n:$(rss_kib "$p")"
    done
    echo -e "$line"
    sleep 0.5
  done
) >"$RUN/conns.tsv" &
SAMPLER=$!

EVENTS=()
upgrade() { # upgrade <old pid> -> sets NEW_PID
  start_edge -u
  NEW_PID=$LAST_EDGE_PID
  sleep 0.5
  EVENTS+=("{\"t\":$(rel),\"event\":\"SIGQUIT\",\"old\":$1,\"new\":$NEW_PID}")
  kill -QUIT "$1"
}
watch_exit() { # watch_exit <pid> <label>: record when it exits
  ( s=$(date +%s.%N); while kill -0 "$1" 2>/dev/null; do sleep 0.1; done
    echo "{\"t\":$(rel),\"event\":\"exited\",\"pid\":$1,\"after_signal_s\":$(echo "$(date +%s.%N) - $s" | bc)}" >>"$RUN/exits.jsonl" ) &
}
: >"$RUN/exits.jsonl"

case $MODE in
  upgrade)
    sleep 7;  upgrade "$PID_A"; PID_B=$NEW_PID; watch_exit "$PID_A"
    sleep 10; upgrade "$PID_B"; PID_C=$NEW_PID; watch_exit "$PID_B"
    ;;
  restart)
    sleep 7
    EVENTS+=("{\"t\":$(rel),\"event\":\"SIGTERM\",\"old\":$PID_A}")
    kill -TERM "$PID_A"; watch_exit "$PID_A"
    # the old process closes its listener on SIGTERM; the new one binds after it is gone
    for _ in $(seq 100); do kill -0 "$PID_A" 2>/dev/null || break; sleep 0.05
      ss -Hltn "( sport = :$EDGE_PORT )" | grep -q . || break; done
    start_edge; EVENTS+=("{\"t\":$(rel),\"event\":\"started\",\"new\":$LAST_EDGE_PID}")
    ;;
  baseline) ;;
esac

wait $LOAD
kill $SAMPLER 2>/dev/null || true
sleep 0.5
OUTF=$ROOT/out/reload-$MODE.json
jq -c --argjson ev "[$(IFS=,; echo "${EVENTS[*]:-}")]" --slurpfile ex "$RUN/exits.jsonl" \
   '{mode:"'"$MODE"'", load:., events:$ev, exits:$ex}' "$RUN/load.json" >"$OUTF"
cp "$RUN/conns.tsv" "$ROOT/out/reload-$MODE-conns.tsv"
jq '{mode, events, exits, http:.load.http, ws:.load.ws, sse:.load.sse, timeline:.load.timeline_ms, errors:.load.error_details}' "$OUTF"
grep -c "ERROR" "$RUN/edge.log" | sed 's/^/edge ERROR log lines: /'
grep "ERROR" "$RUN/edge.log" | sed -E 's/^\[[^]]*\] //; s/[0-9]+/N/g' | sort | uniq -c | sort -rn | head -8
