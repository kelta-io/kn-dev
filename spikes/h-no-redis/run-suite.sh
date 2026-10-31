#!/usr/bin/env bash
# Spike (h) end to end: start NATS 2.10 (JetStream), run the unit tests, the TTL probe, the
# session / revocation / cache measurements, the rate-limit scenarios across 3+ edge replica
# processes, one NATS outage observed by everything at once, and the NATS 2.11 per-key TTL
# phase. The NATS container is always removed again (also on failure or Ctrl-C).
#
#   ./run-suite.sh                                # everything (~20 min)
#   KN_PHASES="tests ratelimit" ./run-suite.sh
#
# Phases: tests probe sessions revocation cache ratelimit joinleave outage nats211
# Summaries land in results/*.md|txt; raw per-process logs in results/raw/ (gitignored).
set -uo pipefail
root="$(cd "$(dirname "$0")" && pwd)"
cd "$root"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-6}"
cargo="${CARGO:-$HOME/.cargo/bin/cargo}"
phases="${KN_PHASES:-tests probe sessions revocation cache ratelimit joinleave outage nats211}"
R="$root/results"
RAW="$R/raw"
P="$root/plans"
B="$root/target/release/kn-spike-h"
NATS_211="nats:2.11-alpine@sha256:e4bf19f15fd3218814a4e3c9e0064e1334bd8aa20d5984b9f1a0afd084f8cc00"
FAILED=0
mkdir -p "$R" "$RAW"

cleanup() {
  pkill -9 -f "$B " 2>/dev/null
  "$root/scripts/down.sh"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

log() { echo "== $(date +%H:%M:%S) $*"; }
mark() { echo "$*" | tee -a "$R/summary.txt"; }
has() { [[ " $phases " == *" $1 "* ]]; }
nats_up() { eval "$(KN_NATS_IMAGE="${1:-}" "$root/scripts/up.sh")"; docker exec kn-spike-h-nats nats-server --version; }
start_at() { echo $(( $(date +%s%3N) + ${1:-2000} )); }

# edges <dir> <cluster> <mode> <plan> <start_ms> <ids...>: replicas in the background; pids in EDGE_PIDS.
edges() {
  local dir="$1" cluster="$2" mode="$3" plan="$4" st="$5"; shift 5
  EDGE_PIDS=()
  for id in "$@"; do
    "$B" edge --id "$id" --cluster "$cluster" --mode "$mode" --plan "$plan" --start-ms "$st" \
      --log "$dir/$id.log" 2>>"$dir/$id.err" &
    EDGE_PIDS+=("$!")
  done
}

log "build (release)"
"$cargo" build --release 2>&1 | tail -1
: > "$R/summary.txt"

if has tests; then
  log "unit tests"
  "$cargo" test --workspace --release 2>&1 | tee "$R/tests.txt" | grep -E "^test |test result"
  grep -q "FAILED\|panicked" "$R/tests.txt" && FAILED=1
fi

nats_up

# ---------------------------------------------------------------------------------- probe
if has probe; then
  log "ttl-probe on NATS 2.10"
  { echo "## NATS 2.10"; "$B" ttl-probe --prefix kn_probe; } | tee "$R/probe.txt"
fi

# ------------------------------------------------------------------------------- sessions
if has sessions; then
  log "sessions: op latency (bucket-per-class TTL, NATS 2.10)"
  { echo "| run | op | n | p50 µs | p90 µs | p99 µs | max µs | ops/s | errors |"
    echo "|---|---|---|---|---|---|---|---|---|"; } > "$R/sessions.md"
  "$B" sessions-bench --n 2000 --concurrency 1 --preload 10000 --label "2.10 bucket, c=1, 10k stored" --out "$R/sessions.md" | tee -a "$R/summary.txt"
  "$B" sessions-bench --n 5000 --concurrency 32 --preload 10000 --label "2.10 bucket, c=32, 10k stored" --out "$R/sessions.md" | tee -a "$R/summary.txt"
fi

# ----------------------------------------------------------------------------- revocation
if has revocation; then
  dir="$RAW/revocation"; rm -rf "$dir"; mkdir -p "$dir"
  { echo "| run | listener | received | p50 ms | p90 ms | p99 ms | max ms |"
    echo "|---|---|---|---|---|---|---|"; } > "$R/revocation.md"
  log "revocation: preload 100k markers, cold-start 3 listeners"
  "$B" revoke-preload --count 100000 --bucket kn_rev_bench | tee -a "$R/summary.txt"
  for l in L1 L2 L3; do
    "$B" revoke-listen --id "$l" --duration 75 --bucket kn_rev_bench --log "$dir/$l.log" --ready "$dir/$l.ready" &
  done
  until [[ -f $dir/L1.ready && -f $dir/L2.ready && -f $dir/L3.ready ]]; do sleep 0.1; done
  grep -h "^# synced" "$dir"/L*.log | sed 's/^# /cold start (100k markers): /' | tee -a "$R/summary.txt"
  log "revocation: 3000 paced at 100/s, then a burst of 2000 (64 in flight)"
  "$B" revoke-emit --count 3000 --rate 100 --bucket kn_rev_bench --tag p --log "$dir/emit-paced.log"
  "$B" revoke-emit --count 2000 --rate 1000000 --concurrency 64 --bucket kn_rev_bench --tag b --log "$dir/emit-burst.log"
  wait
  "$B" revoke-report --emit "$dir/emit-paced.log" --listen "$dir/L1.log,$dir/L2.log,$dir/L3.log" --label "paced 100/s" --out "$R/revocation.md"
  "$B" revoke-report --emit "$dir/emit-burst.log" --listen "$dir/L1.log,$dir/L2.log,$dir/L3.log" --label "burst 2000, 64 in flight" --out "$R/revocation.md"
fi

# ---------------------------------------------------------------------------------- cache
if has cache; then
  dir="$RAW/cache"; rm -rf "$dir"; mkdir -p "$dir"
  { echo "| run | reader | versions | staleness p50 / p90 / p99 / max ms (invalidation published) | invalidation lost | bounded by TTL | counters |"
    echo "|---|---|---|---|---|---|---|"; } > "$R/cache.md"
  log "cache: writer every 200 ms for 30 s; 2 readers with invalidation, 1 without (TTL 2 s)"
  echo "0 0" > "$dir/source"
  "$B" cache-reader --id inv1 --file "$dir/source" --ttl-ms 2000 --duration 33 --log "$dir/inv1.log" &
  "$B" cache-reader --id inv2 --file "$dir/source" --ttl-ms 2000 --duration 33 --log "$dir/inv2.log" &
  "$B" cache-reader --id noinv --file "$dir/source" --ttl-ms 2000 --duration 33 --no-invalidation --log "$dir/noinv.log" &
  sleep 1
  "$B" cache-writer --file "$dir/source" --interval-ms 200 --duration 30 --log "$dir/writer.log"
  wait
  "$B" cache-report --writer "$dir/writer.log" --readers "$dir/inv1.log,$dir/inv2.log,$dir/noinv.log" --label "steady" --ttl-ms 2000 --out "$R/cache.md"
fi

# ------------------------------------------------------------------------------ ratelimit
if has ratelimit; then
  log "ratelimit group A: 10 concurrent scenarios, 3 replicas each (~4 min)"
  st=$(start_at 3000); all=()
  declare -A plan_of=(
    [ov-sync]=overload-2x [ov-static]=overload-2x [ov-local]=overload-2x
    [near-sync]=near-1.2x [near-static]=near-1.2x [under-sync]=under-0.8x
    [user-ip]=per-user-ip [lockout]=lockout-10x [burst-sync]=burst-window [burst-local]=burst-window
  )
  declare -A mode_of=(
    [ov-sync]=sync [ov-static]=static [ov-local]=local [near-sync]=sync [near-static]=static
    [under-sync]=sync [user-ip]=sync [lockout]=sync [burst-sync]=sync [burst-local]=local
  )
  for s in "${!plan_of[@]}"; do
    d="$RAW/rl-$s"; rm -rf "$d"; mkdir -p "$d"
    edges "$d" "$s" "${mode_of[$s]}" "$P/${plan_of[$s]}.json" "$st" r1 r2 r3
    all+=("${EDGE_PIDS[@]}")
  done
  wait "${all[@]}"
fi

# ------------------------------------------------------------------------------ joinleave
if has joinleave; then
  log "ratelimit group B: join at 60, graceful leave at 120, kill -9 at 180, join at 240 (5 min)"
  d="$RAW/rl-join-leave"; rm -rf "$d"; mkdir -p "$d"
  plan="$P/join-leave.json"; st=$(start_at 3000); t0=$(( st / 1000 ))
  "$B" edge --id r1 --cluster jl --mode sync --plan "$plan" --start-ms "$st" --log "$d/r1.log" 2>>"$d/r1.err" & p1=$!
  "$B" edge --id r2 --cluster jl --mode sync --plan "$plan" --start-ms "$st" --log "$d/r2.log" 2>>"$d/r2.err" & p2=$!
  "$B" edge --id r3 --cluster jl --mode sync --plan "$plan" --start-ms "$st" --until 120 --log "$d/r3.log" 2>>"$d/r3.err" & p3=$!
  sleep_until() { local target=$(( st + $1 * 1000 )); while (( $(date +%s%3N) < target )); do sleep 0.05; done; }
  sleep_until 59
  "$B" edge --id r4 --cluster jl --mode sync --plan "$plan" --start-ms "$st" --log "$d/r4.log" 2>>"$d/r4.err" & p4=$!
  sleep_until 180
  kill -9 "$p2"; mark "join-leave: r2 kill -9 at t=$(( ($(date +%s%3N) - st) )) ms"
  sleep_until 239
  "$B" edge --id r5 --cluster jl --mode sync --plan "$plan" --start-ms "$st" --log "$d/r5.log" 2>>"$d/r5.err" & p5=$!
  wait "$p1" "$p3" "$p4" "$p5" 2>/dev/null; wait "$p2" 2>/dev/null
fi

# --------------------------------------------------------------------------------- outage
if has outage; then
  log "outage: NATS kill -9 at t=70 s, back at t=85 s; edges, sessions, revocation and caches all watching"
  d="$RAW/outage"; rm -rf "$d"; mkdir -p "$d/shift" "$d/steady"
  st=$(start_at 3000)
  edges "$d/shift" out-shift sync "$P/outage-shift.json" "$st" r1 r2 r3; e1=("${EDGE_PIDS[@]}")
  edges "$d/steady" out-steady sync "$P/outage-steady.json" "$st" r1 r2 r3; e2=("${EDGE_PIDS[@]}")
  "$B" sessions-outage --duration 120 --rate 100 --log "$d/sessions.log" > "$d/sessions.out" & ps=$!
  for l in L1 L2 L3; do
    "$B" revoke-listen --id "$l" --duration 140 --bucket kn_rev_outage --log "$d/$l.log" --ready "$d/$l.ready" &
  done
  until [[ -f $d/L1.ready && -f $d/L2.ready && -f $d/L3.ready ]]; do sleep 0.1; done
  echo "0 0" > "$d/source"
  "$B" cache-reader --id inv1 --file "$d/source" --ttl-ms 2000 --duration 130 --log "$d/cache-inv1.log" &
  "$B" cache-reader --id inv2 --file "$d/source" --ttl-ms 2000 --duration 130 --log "$d/cache-inv2.log" &
  "$B" cache-writer --file "$d/source" --interval-ms 200 --duration 125 --log "$d/cache-writer.log" &
  # Revocations from t=40 to t=120 at 20/s; the outage ones retry (stand-in for the outbox).
  sleep_until() { local target=$(( st + $1 * 1000 )); while (( $(date +%s%3N) < target )); do sleep 0.05; done; }
  sleep_until 40
  "$B" revoke-emit --count 1600 --rate 20 --retry --bucket kn_rev_outage --tag o --log "$d/emit.log" &
  sleep_until 70
  k=$(date +%s%3N); docker kill -s KILL kn-spike-h-nats >/dev/null
  sleep_until 85
  s=$(date +%s%3N); docker start kn-spike-h-nats >/dev/null
  echo "$k $s" > "$d/outages"
  mark "outage: NATS killed at $k, started at $s ($(( s - k )) ms)"
  wait
  {
    echo '### sessions (read + touch at 100/s, 1 s op timeout)'
    echo '```'
    "$B" sessions-outage-report --log "$d/sessions.log" --outages "$d/outages" --out "$d/sessions-report.txt" >/dev/null
    cat "$d/sessions-report.txt"
    echo '```'
  } > "$R/outage.md"
  { echo; echo '### revocation during the outage (20/s, writer retries every 100 ms)'
    echo "| run | listener | received | p50 ms | p90 ms | p99 ms | max ms |"
    echo "|---|---|---|---|---|---|---|"; } >> "$R/outage.md"
  "$B" revoke-report --emit "$d/emit.log" --listen "$d/L1.log,$d/L2.log,$d/L3.log" --label "outage run" --out "$R/outage.md" >/dev/null
  awk -v k="$k" -v s="$s" '$3>=0 {sent=int($2/1000); if (sent>=k-1000 && sent<=s) n++; if ($4>1) r++} END {printf "\nmarkers whose first attempt fell in the outage window: %d; retried: %d\n", n, r}' "$d/emit.log" >> "$R/outage.md"
  grep -h "^# end" "$d"/L*.log | sed 's/^/listener /' >> "$R/outage.md"
  { echo; echo '### caches during the outage (writer every 200 ms, TTL 2 s)'
    echo "| run | reader | versions | staleness p50 / p90 / p99 / max ms (invalidation published) | invalidation lost | bounded by TTL | counters |"
    echo "|---|---|---|---|---|---|---|"; } >> "$R/outage.md"
  "$B" cache-report --writer "$d/cache-writer.log" --readers "$d/cache-inv1.log,$d/cache-inv2.log" --label "outage run" --ttl-ms 2000 --out "$R/outage.md" >/dev/null
  grep -h "heartbeat_put_failures\|watch_restarts" "$d"/*/r*.log | sort | uniq -c | sed 's/^/edge /' >> "$R/outage.md"
  cat "$R/outage.md"
fi

# -------------------------------------------------------------------------------- nats211
if has nats211; then
  log "NATS 2.11: per-key TTL probe + per-key session bench"
  "$root/scripts/down.sh"
  nats_up "$NATS_211"
  { echo; echo "## NATS 2.11"; "$B" ttl-probe --prefix kn_probe; } | tee -a "$R/probe.txt"
  [[ -f $R/sessions.md ]] || { echo "| run | op | n | p50 µs | p90 µs | p99 µs | max µs | ops/s | errors |"; echo "|---|---|---|---|---|---|---|---|---|"; } > "$R/sessions.md"
  "$B" sessions-bench --n 2000 --concurrency 1 --preload 10000 --mode perkey --label "2.11 per-key TTL, c=1, 10k stored" --out "$R/sessions.md" | tee -a "$R/summary.txt"
fi

# Rate-limit tables and verdicts, from whatever scenario logs are in results/raw.
if has ratelimit || has joinleave || has outage; then
  log "rate-limit report"
  "$root/scripts/report.sh" | tee -a "$R/summary.txt"
fi

if [[ -f $R/verdicts.txt ]] && grep -q FAIL "$R/verdicts.txt"; then FAILED=1; fi
log "done; summaries in $R"
[[ $FAILED == 0 ]] && log "ALL EXPECTED CHECKS GREEN" || { log "SOME CHECKS FAILED"; exit 1; }
