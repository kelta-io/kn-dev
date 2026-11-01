#!/usr/bin/env bash
# Streaming replication of a pg_search index (physical, like the 3-instance CNPG cluster).
# Part 1: a hot standby from a base backup; writes on the primary; BM25 reads on the standby;
#         then promotion and BM25 reads on the promoted node.
# Part 2: a fresh standby; CREATE INDEX ... USING bm25 on the primary while it replays.
# Writes out/replication.txt. Removes the standby container at the end.
source "$(dirname "$0")/lib.sh"
out="$K_OUT/replication.txt"
sb_psql() { docker exec -i "$K_STANDBY" psql -X -q -v ON_ERROR_STOP=0 -h /tmp -U postgres -d "$K_DB" "$@"; }

start_standby() {
  docker rm -f "$K_STANDBY" >/dev/null 2>&1 || true
  docker run -d --name "$K_STANDBY" --network "$K_NET" --memory 4g --cpus 4 --shm-size 512m \
    -e PGPASSWORD=kn_repl --entrypoint bash "$K_IMAGE" -c "$(cat <<'INNER'
set -e
export PGDATA=/var/lib/postgresql/data/pgdata
pg_basebackup -h kn-spike-k-pg -U kn_repl -D "$PGDATA" -R -X stream -c fast
exec postgres -D "$PGDATA" -c listen_addresses='*' -c unix_socket_directories=/tmp \
  -c shared_preload_libraries=pg_stat_statements,pg_search -c shared_buffers=512MB \
  -c max_worker_processes=16 -c max_connections=100 -c max_wal_senders=5 \
  -c hot_standby=on -c hot_standby_feedback=on
INNER
)" >/dev/null
  local ready=0
  for _ in $(seq 1 240); do
    if docker exec "$K_STANDBY" pg_isready -h /tmp -U postgres -q 2>/dev/null; then ready=1; break; fi
    sleep 1
  done
  [[ $ready == 1 ]] || { echo "standby did not start" >&2; docker logs "$K_STANDBY" 2>&1 | tail -20 >&2; exit 1; }
}

wait_replay() {
  local lsn; lsn="$(su_psql -At -c "SELECT pg_current_wal_lsn()")"
  for _ in $(seq 1 60); do
    [[ "$(sb_psql -At -c "SELECT pg_last_wal_replay_lsn() >= '$lsn'::pg_lsn" 2>/dev/null)" == t ]] && return 0
    sleep 0.5
  done
  echo "standby did not replay to $lsn"
}

check() { # <label> <psql fn>
  echo "--- $1"
  "$2" <<'SQL' 2>&1 | grep -v -E '^\s*$|if you are not sure|^DETAIL'
SET paradedb.planner_warnings = off;
SELECT pg_is_in_recovery() AS in_recovery,
       (SELECT count(*) FROM repl.t WHERE body LIKE 'alpha %') AS heap_alpha,
       (SELECT count(*) FROM repl.t WHERE body LIKE 'omega %') AS heap_omega;
SELECT count(*) AS bm25_alpha FROM repl.t WHERE body ||| 'alpha';
SELECT count(*) AS bm25_omega FROM repl.t WHERE body ||| 'omega';
SELECT count(*) AS bm25_omega_topk FROM (SELECT id FROM repl.t WHERE body ||| 'omega' ORDER BY pdb.score(id) DESC LIMIT 1000) s;
SELECT count(*) AS bm25_beta_deleted_gone FROM repl.t WHERE body ||| 'beta' AND id <= 100;
SQL
}

# A small table on the primary with a known word distribution.
su_psql <<'SQL'
DROP SCHEMA IF EXISTS repl CASCADE;
CREATE SCHEMA repl;
CREATE TABLE repl.t (id int PRIMARY KEY, body text NOT NULL);
INSERT INTO repl.t SELECT g, CASE WHEN g % 10 = 0 THEN 'alpha shared doc ' || g ELSE 'beta doc ' || g END
FROM generate_series(1, 10000) g;
CREATE INDEX repl_t_idx ON repl.t USING bm25 (id, body);
SQL

{
  echo "# primary: $(su_psql -At -c "SELECT version()")"
  echo "# pg_search $(su_psql -At -c "SELECT extversion FROM pg_extension WHERE extname = 'pg_search'")"
  echo "## part 1: standby reads, then promotion"
  start_standby
  wait_replay
  check "standby right after the base backup (truth: alpha 1000, omega 0)" sb_psql
  su_psql <<'SQL'
INSERT INTO repl.t SELECT g, 'omega new doc ' || g FROM generate_series(20001, 20500) g;
DELETE FROM repl.t WHERE id <= 100 AND body LIKE 'beta %';
SQL
  wait_replay
  check "primary after 500 inserts + 90 deletes (truth)" su_psql
  check "standby after replaying those writes" sb_psql
  echo "--- promote the standby: $(sb_psql -At -c "SELECT pg_promote(wait => true)")"
  check "promoted standby (no REINDEX)" sb_psql
  echo "--- promoted standby: a new write, then search for it"
  sb_psql <<'SQL' 2>&1 | grep -v -E '^\s*$|if you are not sure'
SET paradedb.planner_warnings = off;
INSERT INTO repl.t VALUES (30001, 'sigma after promotion');
SELECT count(*) AS bm25_sigma FROM repl.t WHERE body ||| 'sigma';
SQL

  echo "## part 2: CREATE INDEX USING bm25 on the primary while a standby replays"
  start_standby
  wait_replay
  echo "--- standby up, in recovery: $(sb_psql -At -c "SELECT pg_is_in_recovery()")"
  su_psql <<'SQL'
CREATE TABLE repl.t2 (id int PRIMARY KEY, body text NOT NULL);
INSERT INTO repl.t2 SELECT g, 'gamma ' || g FROM generate_series(1, 1000) g;
CREATE INDEX repl_t2_idx ON repl.t2 USING bm25 (id, body);
INSERT INTO repl.t2 VALUES (1001, 'after the index');
SQL
  wait_replay
  sleep 3
  echo "--- standby container state: $(docker inspect -f '{{.State.Status}} exit={{.State.ExitCode}}' "$K_STANDBY")"
  echo "--- standby heap read: $(sb_psql -At -c "SELECT count(*) FROM repl.t2" 2>&1 | head -1)"
  echo "--- standby log after the CREATE INDEX"
  docker logs "$K_STANDBY" 2>&1 | grep -E 'FATAL|PANIC|ERROR|replicas are not supported|CONTEXT|startup process' | head -12
} | tee "$out"
docker rm -f "$K_STANDBY" >/dev/null
su_psql -c "DROP SCHEMA repl CASCADE" >/dev/null
