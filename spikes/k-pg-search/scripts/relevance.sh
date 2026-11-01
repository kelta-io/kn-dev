#!/usr/bin/env bash
# Relevance: today's tsvector ranking vs pg_search BM25 on BEIR SciFact + NFCorpus (test split).
# Writes out/relevance.txt (tables) and out/relevance.csv.
source "$(dirname "$0")/lib.sh"
bash "$K_ROOT/scripts/fetch-datasets.sh" >/dev/null
app_psql < "$K_ROOT/sql/relevance-load.sql"
# JSONL goes in one line per row: CSV mode with quote/delimiter bytes that never occur in the data.
for ds in scifact nfcorpus; do
  for kind in corpus queries; do
    app_psql -c "COPY ir.raw (line) FROM STDIN (FORMAT csv, QUOTE e'\x01', DELIMITER e'\x02')" \
      < "$K_DATA/$ds/$kind.jsonl"
    app_psql -c "UPDATE ir.raw SET ds = '$ds', kind = '$kind' WHERE ds = ''"
  done
  app_psql -c "CREATE TEMP TABLE q (qid text, docid text, rel int);
               COPY q FROM STDIN (FORMAT csv, DELIMITER e'\t', HEADER true);
               INSERT INTO ir.qrels SELECT '$ds', qid, docid, rel FROM q;" < "$K_DATA/$ds/qrels/test.tsv"
done
app_psql < "$K_ROOT/sql/relevance.sql" | tee "$K_OUT/relevance.txt"
app_psql -c "COPY (SELECT * FROM ir.summary ORDER BY ds, qset, ndcg10 DESC) TO STDOUT (FORMAT csv, HEADER true)" \
  > "$K_OUT/relevance.csv"
