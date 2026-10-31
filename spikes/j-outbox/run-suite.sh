#!/usr/bin/env bash
# Spike (j) end to end: start Postgres 15 + NATS 2.10, run the integration tests, the load and
# ceiling runs, the crash tests and the DB-cost runs, and always remove the containers again
# (also on failure or Ctrl-C).
#
#   ./run-suite.sh                          # everything (~25 min)
#   KN_PHASES="tests load crash-relay" ./run-suite.sh
#
# Phases: tests notify load baseline ceiling backlog crash-relay crash-failpoint crash-writer
#         crash-nats dupwindow jobs bloat
# Summaries land in results/*.md|txt; raw per-event logs in results/raw/ (gitignored).
set -uo pipefail
root="$(cd "$(dirname "$0")" && pwd)"
cd "$root"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-6}"
cargo="${CARGO:-$HOME/.cargo/bin/cargo}"
phases="${KN_PHASES:-tests notify load baseline ceiling backlog crash-relay crash-failpoint crash-writer crash-nats dupwindow jobs bloat}"
R="${KN_RESULTS:-$root/results}"
RAW="$R/raw"
mkdir -p "$R" "$RAW"
B="$root/target/release/kn-spike-j"
FAILED=0
CHILDREN=()

cleanup() {
  for p in "${CHILDREN[@]:-}"; do [[ -n "$p" ]] && kill -9 "$p" 2>/dev/null; done
  pkill -9 -f "$B " 2>/dev/null
  "$root/scripts/down.sh"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

log() { echo "== $(date +%H:%M:%S) $*"; }
psqlc() { docker exec kn-spike-j-pg psql -U postgres -d kn_spike -Atc "$1"; }
rand() { echo $(( $1 + RANDOM % ($2 - $1 + 1) )); }
mark() { echo "$*" | tee -a "$R/summary.txt"; }

wait_drained() { # $1 timeout s
  local deadline=$(( $(date +%s) + ${1:-180} )) zero=0
  while (( $(date +%s) < deadline )); do
    local n; n="$(psqlc "select count(*) from outbox" 2>/dev/null || echo x)"
    if [[ "$n" == 0 ]]; then zero=$((zero+1)); (( zero >= 2 )) && return 0; else zero=0; fi
    sleep 0.5
  done
  echo "outbox did not drain: $(psqlc 'select count(*) from outbox')" >&2
  return 1
}

start_relay() { # name args...  -> $LAST = pid (a child of the calling shell, so `wait` works)
  local name="$1"; shift
  "$B" relay --ack-log "$dir/acks-$name.log" --stats-every 10 "$@" >/dev/null 2>>"$dir/relay-$name.err" &
  LAST=$!
}

stop() { # graceful stop, then wait until the processes are really gone
  for p in "$@"; do kill -TERM "$p" 2>/dev/null; done
  for p in "$@"; do wait "$p" 2>/dev/null; while kill -0 "$p" 2>/dev/null; do sleep 0.1; done; done
}

wal_lsn() { psqlc "select pg_current_wal_lsn()"; }
wal_diff() { psqlc "select pg_wal_lsn_diff('$2','$1')::bigint"; }

dbstats() { # label
  psqlc "select '$1', relname, n_tup_ins, n_tup_del, n_tup_upd, n_dead_tup, autovacuum_count,
           pg_relation_size(relid), pg_indexes_size(relid)
         from pg_stat_user_tables where relname in ('outbox','orders','job') order by relname" \
    | tr '|' ' ' >> "$R/dbstats.txt"
}

verify() { # label [expect=pass|fail]
  local out; out="$("$B" verify 2>&1)"; local rc=$?
  mark "$1: $out"
  if [[ "${2:-pass}" == pass && $rc != 0 ]]; then FAILED=1; fi
  return 0
}

report() { # label writer-glob ack-glob [extra]
  local label="$1" w a; w="$(ls $2 2>/dev/null | paste -sd,)"; a="$(ls $3 2>/dev/null | paste -sd,)"; shift 3
  "$B" report --label "$label" --writer-logs "$w" --ack-logs "$a" --out "$R/lag.md" "$@" | tail -1
}

scenario() { # name -> fresh tables + stream, $dir
  dir="$RAW/$1"; mkdir -p "$dir"; find "$dir" -mindepth 1 -delete
  "$B" setup --reset "${@:2}" >/dev/null || { echo "setup failed" >&2; exit 1; }
}

log "build (release)"
"$cargo" build --release -p kn-outbox 2>&1 | tail -1
log "start kn-spike-j-pg + kn-spike-j-nats"
eval "$("$root/scripts/up.sh")"
docker exec kn-spike-j-pg postgres --version
docker exec kn-spike-j-nats nats-server --version
: > "$R/summary.txt"; : > "$R/dbstats.txt"
[[ -f "$R/lag.md" ]] || true
{ echo "| run | commits | commits/s | min/max per s | lag samples | p50 ms | p90 ms | p99 ms | p99.9 ms | max ms | insert→ack p99 ms |"
  echo "|---|---|---|---|---|---|---|---|---|---|---|"; } > "$R/lag.md"

has() { [[ " $phases " == *" $1 "* ]]; }

# ------------------------------------------------------------------------------------- tests
if has tests; then
  log "unit + integration tests"
  "$cargo" test --workspace --release 2>&1 | tee "$R/tests.txt" | grep -E "^test |test result"
  grep -q "FAILED\|panicked" "$R/tests.txt" && FAILED=1
fi

# ------------------------------------------------------------------------- notify modes @ 1k
if has notify; then
  for mode in in-tx after-commit none; do
    for poll in 250 20; do
      [[ $mode != none && $poll == 20 ]] && continue
      scenario "notify-$mode-$poll"
      log "notify=$mode poll=${poll}ms: 1k/s for 30 s"
      start_relay a --poll-ms "$poll"; r1=$LAST; start_relay b --poll-ms "$poll"; r2=$LAST
      sleep 0.5
      "$B" writer --rate 1060 --duration 30 --notify "$mode" --log "$dir/writer.log" 2>/dev/null | tee -a "$R/summary.txt"
      wait_drained 60; stop "$r1" "$r2"
      report "notify $mode, poll ${poll} ms, target 1k/s" "$dir/writer.log" "$dir/acks-*.log"
      verify "notify-$mode-$poll"
    done
  done
fi

# --------------------------------------------------------------------------- load 1k x 90 s
if has load; then
  scenario load
  log "load: 1k committed writes/s for 90 s, after-commit notify, 2 relays x 4 tasks"
  l0=$(wal_lsn)
  start_relay a; r1=$LAST; start_relay b; r2=$LAST
  "$B" monitor --out "$dir/depth.log" & m=$!
  sleep 0.5
  "$B" writer --rate 1060 --duration 90 --notify after-commit --log "$dir/writer.log" 2>"$dir/writer.err" | tee -a "$R/summary.txt"
  wait_drained 60; stop "$r1" "$r2" "$m"
  l1=$(wal_lsn)
  report "load 1k/s x 90 s (after-commit)" "$dir/writer.log" "$dir/acks-*.log"
  mark "load: wal_bytes=$(wal_diff "$l0" "$l1") commits=$(wc -l < "$dir/writer.log") max_depth=$(awk '$2>m{m=$2}END{print m+0}' "$dir/depth.log")"
  dbstats load
  verify load
fi

# -------------------------------------------------------------------- baseline: no outbox WAL
if has baseline; then
  scenario baseline
  log "baseline: same create rate, business row only (no outbox)"
  l0=$(wal_lsn)
  "$B" writer --rate 1000 --duration 60 --no-outbox 2>/dev/null | tee -a "$R/summary.txt"
  l1=$(wal_lsn)
  mark "baseline-no-outbox: wal_bytes=$(wal_diff "$l0" "$l1") commits=60000"
  scenario baseline-outbox
  log "baseline: same create rate (creates only) with outbox + relay"
  l0=$(wal_lsn)
  start_relay a; r1=$LAST
  "$B" writer --rate 1000 --duration 60 --update-pct 0 --rollback-pct 0 --notify after-commit --log "$dir/writer.log" 2>/dev/null | tee -a "$R/summary.txt"
  wait_drained 60; stop "$r1"
  l1=$(wal_lsn)
  mark "baseline-with-outbox: wal_bytes=$(wal_diff "$l0" "$l1") commits=$(wc -l < "$dir/writer.log")"
  dbstats baseline-outbox
fi

# ------------------------------------------------------------------------------ ceiling steps
if has ceiling; then
  for rate in 2000 4000 8000 12000 16000; do
    scenario "ceiling-$rate"
    log "ceiling: target $rate ops/s for 30 s (c=128)"
    start_relay a; r1=$LAST; start_relay b; r2=$LAST
    sleep 0.5
    "$B" writer --rate "$rate" --duration 30 --concurrency 128 --notify after-commit --log "$dir/writer.log" 2>/dev/null | tee -a "$R/summary.txt"
    wait_drained 120; stop "$r1" "$r2"
    report "ceiling target $rate ops/s" "$dir/writer.log" "$dir/acks-*.log"
    verify "ceiling-$rate"
  done
fi

# ---------------------------------------------------------------------- relay drain ceiling
if has backlog; then
  for relays in 1 2; do
    scenario "backlog-$relays"
    log "backlog: fill with relays stopped, then drain with $relays relay(s) x 4 tasks"
    "$B" writer --rate 8000 --duration 20 --concurrency 128 --notify none --log "$dir/writer.log" 2>/dev/null | tee -a "$R/summary.txt"
    n=$(psqlc "select count(*) from outbox")
    "$B" monitor --out "$dir/depth.log" --interval-ms 100 & m=$!
    t0=$(date +%s.%N); pids=()
    for i in $(seq 1 "$relays"); do start_relay "r$i"; pids+=("$LAST"); done
    wait_drained 300; t1=$(date +%s.%N)
    stop "${pids[@]}" "$m"
    mark "backlog-$relays: $(awk -v n="$n" -v a="$t0" -v b="$t1" 'BEGIN{printf "drained %d rows in %.1f s = %.0f msgs/s", n, b-a, n/(b-a)}')"
    verify "backlog-$relays"
  done
fi

# -------------------------------------------------------------- crash: kill -9 relays mid-load
if has crash-relay; then
  scenario crash-relay
  log "crash-relay: 1k/s for 90 s, two relay slots, each kill -9'd every 3-7 s and restarted"
  "$B" writer --rate 1060 --duration 90 --notify after-commit --log "$dir/writer.log" 2>"$dir/writer.err" > "$dir/writer.out" & w=$!
  CHILDREN+=("$w")
  until=$(( $(date +%s) + 88 ))
  chaos_relay() {
    local slot=$1 kills=0
    while (( $(date +%s) < until )); do
      start_relay "$slot-$kills"; local p=$LAST
      sleep "$(rand 3 7).$(rand 0 9)"
      kill -9 "$p" 2>/dev/null; wait "$p" 2>/dev/null; kills=$((kills+1))
      sleep "0.$(rand 1 9)"
    done
    echo "$kills" > "$dir/kills-$slot"
  }
  chaos_relay a & c1=$!; chaos_relay b & c2=$!
  wait "$w"; wait "$c1" "$c2"
  cat "$dir/writer.out" | tee -a "$R/summary.txt"
  start_relay final; r1=$LAST; wait_drained 60; stop "$r1"
  kills=$(( $(cat "$dir/kills-a") + $(cat "$dir/kills-b") ))
  dups=$(awk '$4==1{n++}END{print n+0}' "$dir"/acks-*.log)
  mark "crash-relay: relay kill -9 count=$kills duplicate_acks_seen=$dups (re-published, de-duplicated by Nats-Msg-Id)"
  report "crash-relay (kill -9 x$kills)" "$dir/writer.log" "$dir/acks-*.log"
  verify crash-relay
fi

# -------------------------------------------- crash: abort exactly between ack and DELETE
if has crash-failpoint; then
  scenario crash-failpoint
  log "crash-failpoint: relays exit(137) after acks, before DELETE, on 0.2% of batches"
  "$B" writer --rate 1060 --duration 60 --notify after-commit --log "$dir/writer.log" 2>"$dir/writer.err" > "$dir/writer.out" & w=$!
  CHILDREN+=("$w")
  until=$(( $(date +%s) + 58 ))
  chaos_fp() {
    local slot=$1 n=0
    while (( $(date +%s) < until )); do
      "$B" relay --ack-log "$dir/acks-$slot-$n.log" --failpoint-after-ack 0.002 --stats-every 100 2>>"$dir/relay-$slot.err"
      n=$((n+1))
    done
    echo "$n" > "$dir/aborts-$slot"
  }
  chaos_fp a & c1=$!; chaos_fp b & c2=$!
  wait "$w"
  sleep 3; pkill -9 -f "failpoint-after-ack" ; wait "$c1" "$c2" 2>/dev/null
  cat "$dir/writer.out" | tee -a "$R/summary.txt"
  start_relay final; r1=$LAST; wait_drained 60; stop "$r1"
  aborts=$(cat "$dir"/relay-*.err | grep -c "failpoint after_ack")
  dups=$(awk '$4==1{n++}END{print n+0}' "$dir"/acks-*.log)
  mark "crash-failpoint: aborts_between_ack_and_delete=$aborts duplicate_acks_seen=$dups"
  verify crash-failpoint
fi

# ----------------------------------------------------------- crash: kill -9 the writer
if has crash-writer; then
  scenario crash-writer
  log "crash-writer: writer (c=128) kill -9'd every 3-7 s and restarted, for 90 s"
  start_relay a; r1=$LAST; start_relay b; r2=$LAST
  until=$(( $(date +%s) + 90 )); kills=0
  while (( $(date +%s) < until )); do
    "$B" writer --rate 1060 --duration 1000 --concurrency 128 --notify after-commit --log "$dir/writer-$kills.log" 2>>"$dir/writer.err" >/dev/null & w=$!
    sleep "$(rand 3 7).$(rand 0 9)"
    kill -9 "$w" 2>/dev/null; wait "$w" 2>/dev/null; kills=$((kills+1))
  done
  wait_drained 60; stop "$r1" "$r2"
  mark "crash-writer: writer kill -9 count=$kills (in-flight transactions aborted by Postgres)"
  verify crash-writer
fi

# ------------------------------------------------------------- crash: kill -9 NATS twice
if has crash-nats; then
  scenario crash-nats
  log "crash-nats: 1k/s for 100 s; NATS kill -9 at t=20 (down 15 s) and t=60 (down 5 s)"
  start_relay a; r1=$LAST; start_relay b; r2=$LAST
  "$B" monitor --out "$dir/depth.log" --interval-ms 100 & m=$!
  "$B" writer --rate 1060 --duration 100 --notify after-commit --log "$dir/writer.log" 2>"$dir/writer.err" > "$dir/writer.out" & w=$!
  CHILDREN+=("$w")
  sleep 20; k1=$(date +%s%3N); docker kill -s KILL kn-spike-j-nats >/dev/null
  sleep 15; s1=$(date +%s%3N); docker start kn-spike-j-nats >/dev/null
  sleep 25; k2=$(date +%s%3N); docker kill -s KILL kn-spike-j-nats >/dev/null
  sleep 5;  s2=$(date +%s%3N); docker start kn-spike-j-nats >/dev/null
  wait "$w"; cat "$dir/writer.out" | tee -a "$R/summary.txt"
  wait_drained 120; stop "$r1" "$r2" "$m"
  echo "$k1 $s1 $k2 $s2" > "$dir/outages"
  # Catch-up: from each NATS start to the first sample back at <= 50 rows.
  for pair in "$s1:$k2" "$s2:99999999999999"; do
    s=${pair%%:*}; e=${pair##*:}
    peak=$(awk -v s="$s" -v e="$e" '$1>=s-200 && $1<e && $2>m{m=$2}END{print m+0}' "$dir/depth.log")
    back=$(awk -v s="$s" -v e="$e" '$1>s && $1<e && $2>=0 && $2<=50{print $1; exit}' "$dir/depth.log")
    mark "crash-nats: outage ending at $s: backlog peak=$peak rows, back to <=50 rows after $(( ${back:-0} - s )) ms"
  done
  report "crash-nats (all writes)" "$dir/writer.log" "$dir/acks-*.log"
  report "crash-nats (before first outage)" "$dir/writer.log" "$dir/acks-*.log" --to-us "$(( k1 * 1000 ))"
  verify crash-nats
fi

# ------------------------------------------------------ duplicate window vs restart delay
if has dupwindow; then
  for delay in 1 6; do
    scenario "dupwindow-$delay" --dup-window-s 3
    log "dupwindow: 3 s duplicate window, relay exits after acks, restarted after ${delay} s"
    "$B" writer --rate 300 --duration 2 --notify none --log "$dir/writer.log" 2>/dev/null >/dev/null
    "$B" relay --tasks 1 --batch 1000 --failpoint-after-ack 1.0 --ack-log "$dir/acks-fp.log" 2>>"$dir/relay.err"
    sleep "$delay"
    start_relay after; r1=$LAST; wait_drained 30; stop "$r1"
    expect=pass; [[ $delay -gt 3 ]] && expect=fail
    verify "dupwindow restart ${delay}s (window 3 s, expect $expect)" "$expect"
  done
fi

# -------------------------------------------------------------- job queue: kill -9 workers
if has jobs; then
  scenario jobs
  log "jobs: 20k jobs (10% fail 1..6 times, max 5 attempts), 2 worker processes x 4, kill -9 every 2-5 s"
  "$B" jobs-enqueue --count 20000 --fail-pct 10 --max-attempts 5 | tee -a "$R/summary.txt"
  start_relay a; r1=$LAST
  until=$(( $(date +%s) + 25 ))
  chaos_jobs() {
    local slot=$1 kills=0
    while (( $(date +%s) < until )); do
      "$B" jobs-run --workers 4 --lease-ms 1000 --batch 10 --work-ms 5 >>"$dir/jobs-$slot.out" 2>>"$dir/jobs-$slot.err" & local p=$!
      sleep "$(rand 2 5)"
      kill -9 "$p" 2>/dev/null; wait "$p" 2>/dev/null; kills=$((kills+1))
    done
    echo "$kills" > "$dir/kills-$slot"
  }
  chaos_jobs a & c1=$!; chaos_jobs b & c2=$!
  wait "$c1" "$c2"
  "$B" jobs-run --workers 8 --lease-ms 1000 --batch 10 --until-empty | tee -a "$R/summary.txt"
  kills=$(( $(cat "$dir/kills-a") + $(cat "$dir/kills-b") ))
  out="$("$B" jobs-verify --expect-completed 20000 2>&1)" || FAILED=1
  mark "jobs: worker kill -9 count=$kills; $out"
  wait_drained 60; stop "$r1"
  verify "jobs (outbox events from job effects)"
fi

# --------------------------------------- bloat: a long snapshot holds back vacuum mid-load
if has bloat; then
  scenario bloat
  log "bloat: 1k/s for 150 s; a REPEATABLE READ snapshot is held from t=30 to t=90"
  start_relay a; r1=$LAST; start_relay b; r2=$LAST
  "$B" writer --rate 1060 --duration 150 --notify after-commit --log "$dir/writer.log" 2>"$dir/writer.err" > "$dir/writer.out" & w=$!
  CHILDREN+=("$w")
  ( for i in $(seq 1 31); do
      echo "$(date +%s) $(psqlc "select n_dead_tup, autovacuum_count, pg_relation_size('outbox'), pg_indexes_size('outbox') from pg_stat_user_tables where relname='outbox'" | tr '|' ' ')"
      sleep 5
    done ) > "$dir/outbox-stats.log" & st=$!
  sleep 30; h0=$(date +%s%6N)
  docker exec kn-spike-j-pg psql -U postgres -d kn_spike -qAtc "BEGIN ISOLATION LEVEL REPEATABLE READ; SELECT count(*) FROM orders; SELECT pg_sleep(60); COMMIT;" >/dev/null &
  sleep 60; h1=$(date +%s%6N)
  wait "$w"; cat "$dir/writer.out" | tee -a "$R/summary.txt"
  wait_drained 60; stop "$r1" "$r2"; wait "$st" 2>/dev/null
  report "bloat: before snapshot (t<30 s)" "$dir/writer.log" "$dir/acks-*.log" --to-us "$h0"
  report "bloat: snapshot held (30-90 s)" "$dir/writer.log" "$dir/acks-*.log" --from-us "$h0" --to-us "$h1"
  report "bloat: after release (t>90 s)" "$dir/writer.log" "$dir/acks-*.log" --from-us "$h1"
  cp "$dir/outbox-stats.log" "$R/bloat-outbox-stats.txt"
  dbstats bloat
  verify bloat
fi

log "done; summaries in $R"
[[ $FAILED == 0 ]] && log "ALL EXPECTED CHECKS GREEN" || { log "SOME CHECKS FAILED"; exit 1; }
