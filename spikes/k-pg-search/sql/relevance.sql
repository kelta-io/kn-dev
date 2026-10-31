-- Relevance runs. Runs as kn_app after relevance-load.sql and the raw COPY.
\timing off
INSERT INTO ir.docs (ds, id, content)
SELECT ds, line::jsonb->>'_id',
       trim(coalesce(line::jsonb->>'title', '') || ' ' || coalesce(line::jsonb->>'text', ''))
FROM ir.raw WHERE kind = 'corpus';
-- Today's index: to_tsvector('simple', search_content), kept by a BEFORE trigger (V88).
UPDATE ir.docs SET tsv_simple = to_tsvector('simple', content),
                   tsv_english = to_tsvector('english', content);
CREATE INDEX ON ir.docs USING gin (tsv_simple);
CREATE INDEX ON ir.docs USING gin (tsv_english);
DELETE FROM ir.qrels WHERE rel <= 0;
INSERT INTO ir.queries (ds, qid, q)
SELECT r.ds, r.line::jsonb->>'_id', r.line::jsonb->>'text'
FROM ir.raw r WHERE r.kind = 'queries'
  AND EXISTS (SELECT 1 FROM ir.qrels x WHERE x.ds = r.ds AND x.qid = r.line::jsonb->>'_id');
ANALYZE ir.docs;

-- Exactly SearchIndexService.buildTsQuery: split on whitespace, strip [^a-zA-Z0-9@._-],
-- drop empties, suffix ':*', join with ' & '. `joiner` lets the OR variant reuse it.
CREATE FUNCTION ir.build_ts_query(q text, joiner text DEFAULT ' & ') RETURNS text
LANGUAGE sql IMMUTABLE AS $$
  SELECT nullif(string_agg(w || ':*', joiner ORDER BY ord), '')
  FROM (SELECT regexp_replace(w, '[^a-zA-Z0-9@._-]', '', 'g') AS w, ord
        FROM regexp_split_to_table(trim(q), '\s+') WITH ORDINALITY AS t(w, ord)) s
  WHERE w <> ''
$$;

-- Short keyword queries: a global search box gets 1-3 words, not a sentence. For each test
-- query keep its two rarest non-stopword terms (by document frequency in the corpus), in
-- query order. Same input for every system.
CREATE TABLE ir.short_queries AS
WITH df AS (
  SELECT 'scifact' AS ds, word, ndoc FROM ts_stat($$SELECT tsv_simple FROM ir.docs WHERE ds = 'scifact'$$)
  UNION ALL
  SELECT 'nfcorpus', word, ndoc FROM ts_stat($$SELECT tsv_simple FROM ir.docs WHERE ds = 'nfcorpus'$$)
), toks AS (
  SELECT q.ds, q.qid, t.tok, min(t.ord) AS ord
  FROM ir.queries q, regexp_split_to_table(lower(q.q), '[^a-z0-9]+') WITH ORDINALITY AS t(tok, ord)
  WHERE length(t.tok) >= 3 AND to_tsvector('english', t.tok) <> ''::tsvector
  GROUP BY 1, 2, 3
), ranked AS (
  SELECT k.*, d.ndoc, row_number() OVER (PARTITION BY k.ds, k.qid ORDER BY d.ndoc, k.tok) AS rn
  FROM toks k JOIN df d ON d.ds = k.ds AND d.word = k.tok
)
SELECT ds, qid, string_agg(tok, ' ' ORDER BY ord) AS q
FROM ranked WHERE rn <= 2 GROUP BY ds, qid;

-- One BM25 table per (dataset, tokenizer): pg_search allows one index per table and its
-- statistics (IDF, average length) are per index, so datasets must not share an index.
DO $$
DECLARE ds text; tok record;
BEGIN
  FOREACH ds IN ARRAY ARRAY['scifact', 'nfcorpus'] LOOP
    FOR tok IN SELECT * FROM (VALUES
        ('unicode', 'content'),
        ('english', $t$(content::pdb.unicode_words('stemmer=english', 'stopwords_language=english'))$t$)
      ) v(name, expr) LOOP
      EXECUTE format('CREATE TABLE ir.%I (id text PRIMARY KEY, content text NOT NULL)',
                     'p_' || ds || '_' || tok.name);
      EXECUTE format('INSERT INTO ir.%I SELECT id, content FROM ir.docs WHERE ds = %L',
                     'p_' || ds || '_' || tok.name, ds);
      -- key_field is a no-op from 0.26.0 (it warns); the first column is the key.
      EXECUTE format('CREATE INDEX ON ir.%I USING bm25 (id, %s)',
                     'p_' || ds || '_' || tok.name, tok.expr);
    END LOOP;
  END LOOP;
END $$;

-- Runs one variant over one query set and stores the top 100.
-- The SQL for each variant is a format() template: %1$L = the raw query text,
-- %2$L = the dataset, %3$I = the BM25 table. A query that errors counts as zero results,
-- as SearchIndexService.search catches and returns an empty list.
CREATE FUNCTION ir.run_variant(p_variant text, p_qset text, p_sql text) RETURNS void
LANGUAGE plpgsql AS $$
DECLARE r record; t0 timestamptz; total float8; errs int; n int; v_ds text;
BEGIN
  FOREACH v_ds IN ARRAY ARRAY['scifact', 'nfcorpus'] LOOP
    total := 0; errs := 0; n := 0;
    FOR r IN SELECT qid, q FROM ir.queries WHERE ir.queries.ds = v_ds AND p_qset = 'full'
             UNION ALL
             SELECT qid, q FROM ir.short_queries s WHERE s.ds = v_ds AND p_qset = 'short'
    LOOP
      n := n + 1;
      t0 := clock_timestamp();
      BEGIN
        EXECUTE format(
          'INSERT INTO ir.run (ds, variant, qset, qid, rank, docid, score)
           SELECT %2$L, %4$L, %5$L, %6$L, row_number() OVER (), docid, score FROM (' || p_sql || ') hits',
          r.q, v_ds, 'p_' || v_ds || '_' || split_part(p_variant, ':', 2), p_variant, p_qset, r.qid);
      EXCEPTION WHEN OTHERS THEN
        errs := errs + 1;
      END;
      total := total + extract(epoch FROM clock_timestamp() - t0) * 1000;
    END LOOP;
    INSERT INTO ir.timing VALUES (v_ds, p_variant, p_qset, n, total, errs);
  END LOOP;
END $$;

-- Variant name = '<label>:<bm25 tokenizer or ->'.
CREATE TABLE ir.variants (variant text PRIMARY KEY, family text, descr text, sql text);
INSERT INTO ir.variants VALUES
-- Today, exactly: simple config, AND of prefix terms, ts_rank default normalization,
-- ORDER BY rank DESC then id (the reference adds collection_name, record_id).
('ts_ref:-', 'tsvector (today)', 'simple, AND of prefix terms, ts_rank(v,q)',
 $q$SELECT id AS docid, ts_rank(tsv_simple, to_tsquery('simple', ir.build_ts_query(%1$L))) AS score
    FROM ir.docs WHERE ds = %2$L AND tsv_simple @@ to_tsquery('simple', ir.build_ts_query(%1$L))
    ORDER BY 2 DESC, 1 LIMIT 100$q$),
('ts_or_prefix:-', 'tsvector (tuned)', 'simple, OR of prefix terms, ts_rank(v,q)',
 $q$SELECT id AS docid, ts_rank(tsv_simple, to_tsquery('simple', ir.build_ts_query(%1$L, ' | '))) AS score
    FROM ir.docs WHERE ds = %2$L AND tsv_simple @@ to_tsquery('simple', ir.build_ts_query(%1$L, ' | '))
    ORDER BY 2 DESC, 1 LIMIT 100$q$),
('ts_en_web:-', 'tsvector (tuned)', 'english, websearch_to_tsquery (AND, stemmed), ts_rank(v,q,1)',
 $q$SELECT id AS docid, ts_rank(tsv_english, websearch_to_tsquery('english', %1$L), 1) AS score
    FROM ir.docs WHERE ds = %2$L AND tsv_english @@ websearch_to_tsquery('english', %1$L)
    ORDER BY 2 DESC, 1 LIMIT 100$q$),
('ts_en_or:-', 'tsvector (tuned)', 'english, OR of stemmed terms, ts_rank(v,q,1)',
 $q$SELECT id AS docid, ts_rank(tsv_english, replace(plainto_tsquery('english', %1$L)::text, '&', '|')::tsquery, 1) AS score
    FROM ir.docs WHERE ds = %2$L AND tsv_english @@ replace(plainto_tsquery('english', %1$L)::text, '&', '|')::tsquery
    ORDER BY 2 DESC, 1 LIMIT 100$q$),
('ts_en_or_cd:-', 'tsvector (tuned)', 'english, OR of stemmed terms, ts_rank_cd(v,q,1)',
 $q$SELECT id AS docid, ts_rank_cd(tsv_english, replace(plainto_tsquery('english', %1$L)::text, '&', '|')::tsquery, 1) AS score
    FROM ir.docs WHERE ds = %2$L AND tsv_english @@ replace(plainto_tsquery('english', %1$L)::text, '&', '|')::tsquery
    ORDER BY 2 DESC, 1 LIMIT 100$q$),
('bm25_and:unicode', 'pg_search', 'unicode_words, match conjunction &&&',
 $q$SELECT id AS docid, pdb.score(id)::float8 AS score FROM ir.%3$I WHERE content &&& %1$L
    ORDER BY pdb.score(id) DESC, id LIMIT 100$q$),
('bm25_or:unicode', 'pg_search', 'unicode_words, match disjunction |||',
 $q$SELECT id AS docid, pdb.score(id)::float8 AS score FROM ir.%3$I WHERE content ||| %1$L
    ORDER BY pdb.score(id) DESC, id LIMIT 100$q$),
('bm25_and:english', 'pg_search', 'unicode_words + english stemmer + stopwords, &&&',
 $q$SELECT id AS docid, pdb.score(id)::float8 AS score FROM ir.%3$I WHERE content &&& %1$L
    ORDER BY pdb.score(id) DESC, id LIMIT 100$q$),
('bm25_or:english', 'pg_search', 'unicode_words + english stemmer + stopwords, |||',
 $q$SELECT id AS docid, pdb.score(id)::float8 AS score FROM ir.%3$I WHERE content ||| %1$L
    ORDER BY pdb.score(id) DESC, id LIMIT 100$q$);

SELECT ir.run_variant(variant, qset, sql)
FROM ir.variants, (VALUES ('full'), ('short')) qs(qset) ORDER BY variant, qset;

-- nDCG@10 (gain = graded relevance, log2 discount, as pytrec_eval/BEIR) and recall@100.
-- Every test query counts; a query with no hits scores 0.
CREATE VIEW ir.per_query AS
WITH qs AS (
  SELECT q.ds, q.qid, v.variant, s.qset
  FROM ir.queries q CROSS JOIN ir.variants v CROSS JOIN (VALUES ('full'), ('short')) s(qset)
  WHERE s.qset = 'full' OR EXISTS (SELECT 1 FROM ir.short_queries x WHERE x.ds = q.ds AND x.qid = q.qid)
), ideal AS (
  SELECT ds, qid, sum(rel / log(2, rn + 1)) FILTER (WHERE rn <= 10) AS idcg10, count(*) AS nrel
  FROM (SELECT ds, qid, rel, row_number() OVER (PARTITION BY ds, qid ORDER BY rel DESC) AS rn
        FROM ir.qrels) x GROUP BY ds, qid
), got AS (
  SELECT r.ds, r.variant, r.qset, r.qid,
         coalesce(sum(g.rel / log(2, r.rank + 1)) FILTER (WHERE r.rank <= 10), 0) AS dcg10,
         count(g.docid) AS hits100, count(*) AS returned
  FROM ir.run r LEFT JOIN ir.qrels g ON g.ds = r.ds AND g.qid = r.qid AND g.docid = r.docid
  GROUP BY 1, 2, 3, 4
)
SELECT qs.ds, qs.variant, qs.qset, qs.qid,
       coalesce(got.dcg10, 0) / ideal.idcg10 AS ndcg10,
       coalesce(got.hits100, 0)::float8 / ideal.nrel AS recall100,
       coalesce(got.returned, 0) AS returned
FROM qs JOIN ideal USING (ds, qid) LEFT JOIN got USING (ds, variant, qset, qid);

CREATE VIEW ir.summary AS
SELECT p.ds, p.qset, p.variant, v.family, v.descr,
       count(*) AS queries,
       round(avg(ndcg10)::numeric, 4) AS ndcg10,
       round(avg(recall100)::numeric, 4) AS recall100,
       round(avg((returned = 0)::int)::numeric, 4) AS zero_result_rate,
       round((t.total_ms / t.n_queries)::numeric, 2) AS ms_per_query,
       t.errors
FROM ir.per_query p JOIN ir.variants v USING (variant)
JOIN ir.timing t ON t.ds = p.ds AND t.variant = p.variant AND t.qset = p.qset
GROUP BY p.ds, p.qset, p.variant, v.family, v.descr, t.total_ms, t.n_queries, t.errors;

\echo '== corpus'
SELECT ds, count(*) AS docs, round(avg(length(content))) AS avg_chars FROM ir.docs GROUP BY ds ORDER BY ds;
SELECT ds, count(*) AS test_queries, round(avg(array_length(regexp_split_to_array(trim(q), '\s+'), 1)), 1) AS avg_words
FROM ir.queries GROUP BY ds ORDER BY ds;
SELECT ds, count(*) AS short_queries FROM ir.short_queries GROUP BY ds ORDER BY ds;
\echo '== results'
SELECT ds, qset, variant, family, ndcg10, recall100, zero_result_rate, ms_per_query, errors
FROM ir.summary ORDER BY ds, qset, ndcg10 DESC;

-- Paired comparison per query (nDCG@10): mean difference, wins/losses, and a two-sided
-- paired t-test with the normal approximation (n >= 296 queries per row).
\echo '== paired nDCG@10 differences (a minus b)'
WITH pairs(a, b) AS (VALUES
  ('bm25_or:english', 'ts_en_or:-'),
  ('bm25_or:english', 'ts_ref:-'),
  ('ts_en_or:-', 'ts_ref:-'),
  ('bm25_and:unicode', 'ts_ref:-')
), d AS (
  SELECT p.a, p.b, x.ds, x.qset, x.ndcg10 - y.ndcg10 AS diff
  FROM pairs p
  JOIN ir.per_query x ON x.variant = p.a
  JOIN ir.per_query y ON y.variant = p.b AND y.ds = x.ds AND y.qset = x.qset AND y.qid = x.qid
)
SELECT ds, qset, a, b, count(*) AS n,
       round(avg(diff)::numeric, 4) AS mean_diff,
       sum((diff > 0)::int) AS a_wins, sum((diff < 0)::int) AS b_wins,
       round((avg(diff) / (stddev_samp(diff) / sqrt(count(*))))::numeric, 2) AS t,
       round(erfc(abs(avg(diff) / (stddev_samp(diff) / sqrt(count(*)))) / sqrt(2))::numeric, 4) AS p_two_sided
FROM d GROUP BY ds, qset, a, b ORDER BY ds, qset, a, b;
