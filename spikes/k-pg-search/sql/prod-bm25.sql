-- Production half, BM25 step. Runs in the LOCAL spike container (kn-spike-k-pg), never on the
-- clone. Input: kp.si_full and kp.queries, loaded by scripts/prod-bm25.sh from prod/ (copies
-- of the clone's rebuilt index and query log). One table per tokenizer, as in relevance.sql;
-- one index over all tenants with a tenant term filter, as a shared prod table would be.
\set ON_ERROR_STOP 1
\timing off
DO $$
DECLARE tok record;
BEGIN
  -- en_split: the same english tokenizer over text with every non-alphanumeric run replaced
  -- by a space (kspike.split on the clone), so both engines see the same tokens.
  FOR tok IN SELECT * FROM (VALUES
      ('uni', 'search_content'),
      ('en',  $t$(search_content::pdb.unicode_words('stemmer=english', 'stopwords_language=english'))$t$),
      ('en_split', $t$(search_content::pdb.unicode_words('stemmer=english', 'stopwords_language=english'))$t$)
    ) v(name, expr) LOOP
    EXECUTE format('DROP TABLE IF EXISTS kp.%I', 'si_' || tok.name);
    EXECUTE format('CREATE TABLE kp.%I (id bigint PRIMARY KEY, tenant_id text NOT NULL, collection_name text NOT NULL,
                                        record_id text NOT NULL, search_content text NOT NULL)', 'si_' || tok.name);
    EXECUTE format('INSERT INTO kp.%I SELECT id, tenant_id, collection_name, record_id, %s FROM kp.si_full',
                   'si_' || tok.name,
                   CASE WHEN tok.name = 'en_split' THEN $s$regexp_replace(search_content, '[^[:alnum:]]+', ' ', 'g')$s$
                        ELSE 'search_content' END);
    EXECUTE format('CREATE INDEX ON kp.%I USING bm25 (id, %s, (tenant_id::pdb.literal))', 'si_' || tok.name, tok.expr);
  END LOOP;
END $$;

DROP TABLE IF EXISTS kp.hits, kp.timing;
CREATE TABLE kp.hits (variant text, qid bigint, rank int, collection_name text, record_id text, score float8);
CREATE TABLE kp.timing (variant text, qid bigint, ms float8, err bool);
DO $$
DECLARE r record; v record; t0 timestamptz; failed bool;
BEGIN
  FOR v IN SELECT * FROM (VALUES ('bm25_or_uni', 'si_uni', '|||'), ('bm25_or_en', 'si_en', '|||'),
                                 ('bm25_and_en', 'si_en', '&&&'), ('bm25_or_en_split', 'si_en_split', '|||')) x(variant, tbl, op) LOOP
    FOR r IN SELECT qid, tenant_id, q FROM kp.queries LOOP
      t0 := clock_timestamp(); failed := false;
      BEGIN
        EXECUTE format(
          'INSERT INTO kp.hits SELECT %L, %s, row_number() OVER (), collection_name, record_id, score FROM (
             SELECT collection_name, record_id, pdb.score(id)::float8 AS score FROM kp.%I
             WHERE search_content %s %L AND tenant_id === %L
             ORDER BY pdb.score(id) DESC, collection_name, record_id LIMIT 100) h',
          v.variant, r.qid, v.tbl, v.op,
          CASE WHEN v.tbl = 'si_en_split' THEN regexp_replace(r.q, '[^[:alnum:]]+', ' ', 'g') ELSE r.q END,
          r.tenant_id);
      EXCEPTION WHEN OTHERS THEN failed := true;
      END;
      INSERT INTO kp.timing VALUES (v.variant, r.qid, extract(epoch FROM clock_timestamp() - t0) * 1000, failed);
    END LOOP;
  END LOOP;
END $$;
SELECT t.variant, count(*) queries,
       count(*) FILTER (WHERE NOT EXISTS (SELECT 1 FROM kp.hits h WHERE h.variant = t.variant AND h.qid = t.qid)) zero,
       count(*) FILTER (WHERE err) errors, round(avg(ms)::numeric, 2) avg_ms
FROM kp.timing t JOIN kp.queries q USING (qid) WHERE NOT q.probe GROUP BY 1 ORDER BY 1;
