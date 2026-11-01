#!/usr/bin/env bash
# Production half, BM25 step: loads prod/si_full.tsv and prod/queries.tsv (gitignored copies
# of the clone's rebuilt index and query log) into the local spike container, runs
# sql/prod-bm25.sql, and writes the hits back to prod/bm25-hits.tsv. Start the container
# with scripts/pg-up.sh first; remove it with scripts/pg-down.sh.
source "$(dirname "$0")/lib.sh"
P="$K_ROOT/prod"
su_psql -c "DROP SCHEMA IF EXISTS kp CASCADE; CREATE SCHEMA kp;
  CREATE TABLE kp.si_full (id bigserial, tenant_id text, collection_name text, record_id text, search_content text);
  CREATE TABLE kp.queries (qid bigint, tenant_id text, q text, probe bool);"
su_psql -c "\copy kp.si_full (tenant_id, collection_name, record_id, search_content) FROM STDIN" < "$P/si_full.tsv"
su_psql -c "\copy kp.queries FROM STDIN" < "$P/queries.tsv"
su_psql < "$K_ROOT/sql/prod-bm25.sql"
su_psql -c "\copy (SELECT variant, 'si_full', qid, rank, collection_name, record_id, score FROM kp.hits) TO STDOUT" > "$P/bm25-hits.tsv"
su_psql -c "\copy (SELECT variant, 'si_full', qid, ms, err FROM kp.timing) TO STDOUT" > "$P/bm25-timing.tsv"
wc -l "$P/bm25-hits.tsv"
