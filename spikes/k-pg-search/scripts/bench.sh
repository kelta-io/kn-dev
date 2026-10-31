#!/usr/bin/env bash
# Search latency and write throughput on the 1M-row multi-tenant tables (pgbench inside the
# container, unix socket, as kn_app with the tenant bound per transaction).
# Writes out/bench-search.txt, out/bench-write.txt and out/bench-raw.txt.
source "$(dirname "$0")/lib.sh"
SEARCH_T="${KN_BENCH_SEARCH_T:-10}"   # seconds per single-client search run
MIXED_T="${KN_BENCH_MIXED_T:-15}"     # seconds per 8-client mixed run
WRITE_T="${KN_BENCH_WRITE_T:-20}"     # seconds per 8-client write run
app_psql <<'SQL'
CREATE OR REPLACE FUNCTION mt.build_ts_query(q text) RETURNS text LANGUAGE sql IMMUTABLE AS $$
  SELECT nullif(string_agg(w || ':*', ' & ' ORDER BY ord), '')
  FROM (SELECT regexp_replace(w, '[^a-zA-Z0-9@._-]', '', 'g') AS w, ord
        FROM regexp_split_to_table(trim(q), '\s+') WITH ORDINALITY AS t(w, ord)) s
  WHERE w <> '' $$;
ALTER TABLE mt.bench_queries ADD COLUMN IF NOT EXISTS tsq text;
UPDATE mt.bench_queries SET tsq = mt.build_ts_query(q);
SQL
MODE="${1:-all}"   # all | after-vacuum (only the last block; needs a prior full run)
docker exec -u 0 "$K_PG" bash -c "mkdir -p /tmp/pgbench /tmp/pgb && find /tmp/pgbench /tmp/pgb -mindepth 1 -delete"
docker cp "$K_ROOT/scripts/pgbench/." "$K_PG:/tmp/pgbench/" >/dev/null
docker exec -u 0 "$K_PG" bash -c "chown 26 /tmp/pgb && chmod -R a+rX /tmp/pgbench"
raw="$K_OUT/bench-raw-$MODE.txt"; : > "$raw"
pgb() { # <name> <script> <clients> <seconds> [-D ...]
  local name="$1" script="$2" c="$3" t="$4"; shift 4
  docker exec "$K_PG" pgbench -n -h /tmp -U kn_app -d "$K_DB" -f "/tmp/pgbench/$script" \
    -c "$c" -j "$c" -T "$t" --log --log-prefix="/tmp/pgb/$name" "$@" >> "$raw" 2>&1 || true
  { docker exec "$K_PG" bash -c "cat /tmp/pgb/$name.* 2>/dev/null" || true; } | awk '{print $3}' | sort -n |
    awk -v n="$name" -v t="$t" '{a[NR] = $1}
      END { if (NR == 0) { print n, 0, 0, 0, 0; exit }
            i50 = int(NR * 0.50); if (i50 < 1) i50 = 1
            i99 = int(NR * 0.99); if (i99 < 1) i99 = 1
            printf "%s %d %.1f %.2f %.2f\n", n, NR, NR / t, a[i50] / 1000, a[i99] / 1000 }'
}
after_vacuum() {
  echo "# search after the writes and VACUUM"
  pgb "after-vacuum-mixed-bm25_or-c8" "mixed-bm25_or.sql" 8 "$MIXED_T"
  pgb "after-vacuum-mixed-ts_today-c8" "mixed-ts_today.sql" 8 "$MIXED_T"
  pgb "after-vacuum-search-bm25_or-large" "search-bm25_or.sql" 1 "$SEARCH_T" -D tlo=1 -D thi=3
  pgb "after-vacuum-search-bm25_or-small" "search-bm25_or.sql" 1 "$SEARCH_T" -D tlo=300 -D thi=1000
  pgb "after-vacuum-search-ts_today-large" "search-ts_today.sql" 1 "$SEARCH_T" -D tlo=1 -D thi=3
}
if [[ $MODE == after-vacuum ]]; then
  after_vacuum | tee "$K_OUT/bench-after-vacuum.txt"
  exit 0
fi
{
  echo "# name txns tps p50_ms p99_ms   (single client unless named c8)"
  for v in noop ts_today ts_or bm25_and bm25_or bm25_or_term; do
    pgb "search-$v-large"  "search-$v.sql" 1 "$SEARCH_T" -D tlo=1 -D thi=3
    pgb "search-$v-medium" "search-$v.sql" 1 "$SEARCH_T" -D tlo=20 -D thi=60
    pgb "search-$v-small"  "search-$v.sql" 1 "$SEARCH_T" -D tlo=300 -D thi=1000
  done
  for v in noop ts_today bm25_or bm25_or_term; do
    pgb "mixed-$v-c8" "mixed-$v.sql" 8 "$MIXED_T"
  done
} | tee "$K_OUT/bench-search.txt"
{
  echo "# name txns tps p50_ms p99_ms   (8 clients, one upsert per transaction)"
  for t in si_none si_ts si_bm25; do
    pgb "insert-$t-c8" "insert-$t.sql" 8 "$WRITE_T"
    pgb "update-$t-c8" "update-$t.sql" 8 "$WRITE_T"
  done
  echo "# search after the writes (index now has many small segments)"
  pgb "after-writes-mixed-bm25_or-c8" "mixed-bm25_or.sql" 8 "$MIXED_T"
  pgb "after-writes-mixed-ts_today-c8" "mixed-ts_today.sql" 8 "$MIXED_T"
} | tee "$K_OUT/bench-write.txt"
su_psql <<'SQL' | tee -a "$K_OUT/bench-write.txt"
\echo '# sizes after the writes, then after VACUUM (MiB)'
SELECT relname, round(pg_relation_size(oid) / 1048576.0, 1) AS mib FROM pg_class
WHERE relname IN ('si_ts', 'si_ts_vector_gin', 'si_bm25', 'si_bm25_idx', 'si_none') ORDER BY 1;
SELECT count(*) AS segments, sum(num_docs) AS docs, sum(num_deleted) AS deleted FROM pdb.index_segments('mt.si_bm25_idx');
VACUUM mt.si_ts; VACUUM mt.si_bm25; VACUUM mt.si_none;
SELECT relname, round(pg_relation_size(oid) / 1048576.0, 1) AS mib FROM pg_class
WHERE relname IN ('si_ts', 'si_ts_vector_gin', 'si_bm25', 'si_bm25_idx', 'si_none') ORDER BY 1;
SELECT count(*) AS segments, sum(num_docs) AS docs, sum(num_deleted) AS deleted FROM pdb.index_segments('mt.si_bm25_idx');
SQL
after_vacuum | tee "$K_OUT/bench-after-vacuum.txt"
