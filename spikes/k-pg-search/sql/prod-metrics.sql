-- Production half, step 3. Relevance metrics over the hand-labelled sample (kspike.sample,
-- kspike.labels; grades 0/1/2, unlabelled pool docs = 0). Run after prod-variants.sql and
-- after the BM25 hits are loaded into kspike.hits.
--   ndcg10    nDCG@10, graded gain, log2 discount; queries with >= 1 relevant doc only.
--             The ideal ranking uses every judged doc, so a stale index is penalised.
--   succ10    share of ALL sampled queries with a grade >= 1 doc in the top 10
--   target10  share of ALL sampled queries with a grade 2 doc in the top 10
--   mrr10     mean reciprocal rank of the first grade 2 doc (0 if none in the top 10)
--   p5        precision@5 (grade >= 1), queries with >= 1 relevant doc
\set ON_ERROR_STOP 1
DROP VIEW IF EXISTS kspike.per_query CASCADE;
CREATE VIEW kspike.per_query AS
WITH runs AS (SELECT DISTINCT variant, tbl FROM kspike.hits),
grid AS (SELECT r.variant, r.tbl, s.qid FROM runs r CROSS JOIN kspike.sample s),
ideal AS (
  SELECT qid, sum(grade / log(2, rn + 1.0)) FILTER (WHERE rn <= 10) AS idcg, count(*) AS nrel
  FROM (SELECT qid, grade, row_number() OVER (PARTITION BY qid ORDER BY grade DESC) rn
        FROM kspike.labels WHERE grade > 0) x GROUP BY qid),
top AS (
  SELECT h.variant, h.tbl, h.qid, h.rank, coalesce(l.grade, 0) AS grade
  FROM kspike.hits h JOIN kspike.sample s USING (qid)
  LEFT JOIN kspike.labels l ON l.qid = h.qid AND l.collection_name = h.collection_name AND l.record_id = h.record_id
  WHERE h.rank <= 10)
SELECT g.variant, g.tbl, g.qid, i.nrel IS NOT NULL AS has_rel,
       coalesce(sum(t.grade / log(2, t.rank + 1.0)), 0) / nullif(i.idcg, 0) AS ndcg10,
       coalesce(bool_or(t.grade >= 1), false) AS succ10,
       coalesce(bool_or(t.grade = 2), false) AS target10,
       coalesce(1.0 / min(t.rank) FILTER (WHERE t.grade = 2), 0) AS rr10,
       count(*) FILTER (WHERE t.rank <= 5 AND t.grade >= 1) / 5.0 AS p5,
       count(t.rank) AS nhits
FROM grid g LEFT JOIN top t USING (variant, tbl, qid) LEFT JOIN ideal i ON i.qid = g.qid
GROUP BY g.variant, g.tbl, g.qid, i.nrel, i.idcg;

SELECT tbl, variant,
       round(avg(ndcg10) FILTER (WHERE has_rel), 3) AS ndcg10,
       round(avg(p5) FILTER (WHERE has_rel), 3) AS p5,
       round(avg(rr10), 3) AS mrr10,
       round(100.0 * avg(succ10::int), 1) AS succ10_pct,
       round(100.0 * avg(target10::int), 1) AS target10_pct,
       count(*) FILTER (WHERE nhits = 0) AS zero_in_sample
FROM kspike.per_query GROUP BY 1, 2 ORDER BY 1, 3 DESC;

-- Paired nDCG@10 differences (queries with >= 1 relevant doc), two-sided t-test, normal approx.
CREATE OR REPLACE FUNCTION kspike.paired(a text, b text, ta text DEFAULT 'si_full', tb text DEFAULT 'si_full')
RETURNS TABLE (comparison text, n bigint, mean_diff numeric, wins bigint, losses bigint, t numeric, p numeric)
LANGUAGE sql AS $$
  WITH d AS (SELECT x.qid, x.ndcg10 - y.ndcg10 AS d
             FROM kspike.per_query x JOIN kspike.per_query y USING (qid)
             WHERE x.variant = a AND x.tbl = ta AND y.variant = b AND y.tbl = tb AND x.has_rel),
  s AS (SELECT count(*) n, avg(d)::float8 m, stddev_samp(d)::float8 sd, count(*) FILTER (WHERE d > 0) w,
               count(*) FILTER (WHERE d < 0) l FROM d)
  SELECT format('%s/%s - %s/%s', a, ta, b, tb), n, round(m::numeric, 3), w, l,
         round((m / nullif(sd / sqrt(n), 0))::numeric, 2),
         -- two-sided p from the normal CDF (Abramowitz-Stegun 26.2.17)
         round(CASE WHEN sd = 0 OR sd IS NULL THEN 1 ELSE (
           WITH z AS (SELECT abs(m / (sd / sqrt(n))) z),
                k AS (SELECT 1 / (1 + 0.2316419 * z) k, z FROM z)
           SELECT 2 * (exp(-z * z / 2) / sqrt(2 * pi())) *
                  (0.319381530 * k - 0.356563782 * k ^ 2 + 1.781477937 * k ^ 3
                   - 1.821255978 * k ^ 4 + 1.330274429 * k ^ 5) FROM k) END::numeric, 4)
  FROM s
$$;
SELECT * FROM kspike.paired('en_or', 'today')
UNION ALL SELECT * FROM kspike.paired('split_or', 'en_or')
UNION ALL SELECT * FROM kspike.paired('split_or_lastpfx', 'split_or')
UNION ALL SELECT * FROM kspike.paired('split_idf', 'split_or')
UNION ALL SELECT * FROM kspike.paired('split_bm25', 'split_or')
UNION ALL SELECT * FROM kspike.paired('bm25_or_en', 'split_bm25')
UNION ALL SELECT * FROM kspike.paired('bm25_or_en_split', 'split_bm25')
UNION ALL SELECT * FROM kspike.paired('bm25_or_en_split', 'bm25_or_en')
UNION ALL SELECT * FROM kspike.paired('bm25_or_en', 'split_idf')
UNION ALL SELECT * FROM kspike.paired('bm25_or_en', 'split_or')
UNION ALL SELECT * FROM kspike.paired('split_bm25', 'split_bm25', 'si_full', 'si_asis')
UNION ALL SELECT * FROM kspike.paired('en_or_lastpfx', 'en_or')
UNION ALL SELECT * FROM kspike.paired('en_or_pfx', 'en_or')
UNION ALL SELECT * FROM kspike.paired('en_and_or_pfx', 'en_or')
UNION ALL SELECT * FROM kspike.paired('simple_or_pfx', 'en_or')
UNION ALL SELECT * FROM kspike.paired('bm25_or_en', 'en_or')
UNION ALL SELECT * FROM kspike.paired('bm25_or_uni', 'en_or')
UNION ALL SELECT * FROM kspike.paired('bm25_or_en', 'today')
UNION ALL SELECT * FROM kspike.paired('bm25_and_en', 'today')
UNION ALL SELECT * FROM kspike.paired('today', 'today', 'si_full', 'si_asis')
UNION ALL SELECT * FROM kspike.paired('en_or', 'en_or', 'si_full', 'si_asis')
UNION ALL SELECT * FROM kspike.paired('en_or', 'today', 'si_asis', 'si_asis');
