-- Production half, relevance sample and judging pool. Run as superuser on `spike_k` after
-- prod-variants.sql / prod-variants-2.sql (and the BM25 hits loaded into kspike.hits).
-- Sample: every real query of the small tenants, plus 55 queries of the tenant with the most
-- queries, picked by md5(qid || 'spike-k') so the draw is repeatable. Probe-only tenants (no
-- records) are excluded. The pool is the top 10 of every run; the judge grades each pair
-- 2 (the record the query is after), 1 (related) or 0, and the grades go to
-- prod/labels.tsv (qid, collection_name, record_id, grade), which stays local.
\set ON_ERROR_STOP 1
DROP TABLE IF EXISTS kspike.sample, kspike.pool;
CREATE TABLE kspike.sample AS
(SELECT qid FROM kspike.queries q WHERE NOT probe
   AND tenant_id <> (SELECT tenant_id FROM kspike.queries GROUP BY 1 ORDER BY count(*) DESC LIMIT 1))
UNION ALL
(SELECT qid FROM kspike.queries q WHERE NOT probe
   AND tenant_id = (SELECT tenant_id FROM kspike.queries GROUP BY 1 ORDER BY count(*) DESC LIMIT 1)
 ORDER BY md5(qid::text || 'spike-k') LIMIT 55);
CREATE TABLE kspike.pool AS
SELECT DISTINCT h.qid, h.collection_name, h.record_id
FROM kspike.hits h JOIN kspike.sample USING (qid) WHERE h.rank <= 10;
SELECT count(*) AS sample, (SELECT count(*) FROM kspike.pool) AS pairs FROM kspike.sample;
-- After judging:
DROP TABLE IF EXISTS kspike.labels;
CREATE TABLE kspike.labels (qid bigint, collection_name text, record_id text, grade int);
\copy kspike.labels FROM 'prod/labels.tsv'
SELECT count(*) AS judged, count(DISTINCT qid) AS queries,
       count(*) FILTER (WHERE grade = 2) AS grade2, count(*) FILTER (WHERE grade = 1) AS grade1
FROM kspike.labels;
