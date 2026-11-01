-- Production half, step 2. Run as superuser against `spike_k` after prod-build.sql.
-- Replays the captured /api/_search queries (analytics_event, SEARCH_QUERY) through each
-- ranking variant, on the index as it stands (si_asis) and on the rebuilt full index
-- (si_full). Stores the top 100 per query. Superuser + explicit tenant filter: this step
-- measures ranking only; prod-rls.sql checks RLS separately as a NOBYPASSRLS role.
\set ON_ERROR_STOP 1
DROP TABLE IF EXISTS kspike.queries, kspike.hits, kspike.timing, kspike.variants CASCADE;

-- One row per distinct (tenant, query); `events` keeps the frequency, `zero_logged` the share
-- of events the capture flagged empty. `probe` = a tenant with no records at all (smoke tests).
CREATE TABLE kspike.queries AS
SELECT row_number() OVER (ORDER BY min(occurred_at)) AS qid, tenant_id, trim(query) AS q,
       count(*) AS events, count(*) FILTER (WHERE zero_result) AS zero_logged,
       NOT EXISTS (SELECT 1 FROM kspike.si_full f WHERE f.tenant_id = a.tenant_id) AS probe
FROM public.analytics_event a
WHERE event_type = 'SEARCH_QUERY' AND query IS NOT NULL
GROUP BY tenant_id, trim(query);

-- Exactly SearchIndexService.buildTsQuery (joiner ' & '); ' | ' gives the OR form.
CREATE OR REPLACE FUNCTION kspike.build_ts_query(q text, joiner text DEFAULT ' & ') RETURNS text
LANGUAGE sql IMMUTABLE AS $$
  SELECT nullif(string_agg(w || ':*', joiner ORDER BY ord), '')
  FROM (SELECT regexp_replace(w, '[^a-zA-Z0-9@._-]', '', 'g') AS w, ord
        FROM regexp_split_to_table(trim(q), '\s+') WITH ORDINALITY AS t(w, ord)) s
  WHERE w <> ''
$$;
-- english, terms OR'ed; pfx: 'all' = every lexeme a prefix, 'last' = only the last one.
CREATE OR REPLACE FUNCTION kspike.en_or(q text, pfx text DEFAULT 'none', joiner text DEFAULT ' | ') RETURNS tsquery
LANGUAGE sql IMMUTABLE AS $$
  SELECT (CASE pfx
            WHEN 'all'  THEN regexp_replace(t, '''([^'']+)''', '''\1'':*', 'g')
            WHEN 'last' THEN regexp_replace(t, '''([^'']+)''$', '''\1'':*')
            ELSE t END)::tsquery
  FROM (SELECT replace(plainto_tsquery('english', q)::text, ' & ', joiner) AS t) s
$$;

CREATE TABLE kspike.variants (variant text PRIMARY KEY, descr text, sql text);
-- %1$L query text, %2$L tenant id, %3$I table. Returns (collection_name, record_id, score).
INSERT INTO kspike.variants VALUES
('today', 'simple, AND of prefix terms, ts_rank(v,q) (prod SEARCH_QUERY)',
 $q$SELECT collection_name, record_id, ts_rank(tsv_simple, to_tsquery('simple', kspike.build_ts_query(%1$L)))::float8 AS score
    FROM kspike.%3$I WHERE tenant_id = %2$L AND tsv_simple @@ to_tsquery('simple', kspike.build_ts_query(%1$L))
    ORDER BY score DESC, collection_name, record_id LIMIT 100$q$),
('simple_or_pfx', 'simple, OR of prefix terms, ts_rank(v,q,1)',
 $q$SELECT collection_name, record_id, ts_rank(tsv_simple, to_tsquery('simple', kspike.build_ts_query(%1$L, ' | ')), 1)::float8 AS score
    FROM kspike.%3$I WHERE tenant_id = %2$L AND tsv_simple @@ to_tsquery('simple', kspike.build_ts_query(%1$L, ' | '))
    ORDER BY score DESC, collection_name, record_id LIMIT 100$q$),
('en_or', 'english, OR of stemmed terms, ts_rank(v,q,1) (synthetic best)',
 $q$SELECT collection_name, record_id, ts_rank(tsv_english, kspike.en_or(%1$L), 1)::float8 AS score
    FROM kspike.%3$I WHERE tenant_id = %2$L AND tsv_english @@ kspike.en_or(%1$L)
    ORDER BY score DESC, collection_name, record_id LIMIT 100$q$),
('en_or_lastpfx', 'english, OR, last term a prefix, ts_rank(v,q,1)',
 $q$SELECT collection_name, record_id, ts_rank(tsv_english, kspike.en_or(%1$L, 'last'), 1)::float8 AS score
    FROM kspike.%3$I WHERE tenant_id = %2$L AND tsv_english @@ kspike.en_or(%1$L, 'last')
    ORDER BY score DESC, collection_name, record_id LIMIT 100$q$),
('en_or_pfx', 'english, OR, every term a prefix, ts_rank(v,q,1)',
 $q$SELECT collection_name, record_id, ts_rank(tsv_english, kspike.en_or(%1$L, 'all'), 1)::float8 AS score
    FROM kspike.%3$I WHERE tenant_id = %2$L AND tsv_english @@ kspike.en_or(%1$L, 'all')
    ORDER BY score DESC, collection_name, record_id LIMIT 100$q$),
('en_and_or_pfx', 'english, AND of prefix terms; OR of prefix terms when AND finds nothing',
 $q$WITH a AS (SELECT collection_name, record_id, ts_rank(tsv_english, kspike.en_or(%1$L, 'all', ' & '), 1)::float8 AS score
               FROM kspike.%3$I WHERE tenant_id = %2$L AND tsv_english @@ kspike.en_or(%1$L, 'all', ' & ')
               ORDER BY score DESC, collection_name, record_id LIMIT 100)
    SELECT * FROM a
    UNION ALL
    (SELECT collection_name, record_id, ts_rank(tsv_english, kspike.en_or(%1$L, 'all'), 1)::float8
     FROM kspike.%3$I WHERE tenant_id = %2$L AND tsv_english @@ kspike.en_or(%1$L, 'all')
       AND NOT EXISTS (SELECT 1 FROM a)
     ORDER BY 3 DESC, 1, 2 LIMIT 100)$q$);

CREATE TABLE kspike.hits (variant text, tbl text, qid bigint, rank int, collection_name text,
                          record_id text, score float8);
CREATE TABLE kspike.timing (variant text, tbl text, qid bigint, ms float8, err bool);

CREATE OR REPLACE FUNCTION kspike.run(p_variant text, p_tbl text) RETURNS void LANGUAGE plpgsql AS $$
DECLARE r record; t0 timestamptz; v_sql text; failed bool;
BEGIN
  SELECT sql INTO v_sql FROM kspike.variants WHERE variant = p_variant;
  FOR r IN SELECT qid, tenant_id, q FROM kspike.queries LOOP
    t0 := clock_timestamp(); failed := false;
    BEGIN
      EXECUTE format('INSERT INTO kspike.hits SELECT %4$L, %3$L, %5$s, row_number() OVER (), collection_name, record_id, score FROM ('
                     || v_sql || ') h', r.q, r.tenant_id, p_tbl, p_variant, r.qid);
    EXCEPTION WHEN OTHERS THEN failed := true;   -- prod catches and returns an empty list
    END;
    INSERT INTO kspike.timing VALUES (p_variant, p_tbl, r.qid,
                                      extract(epoch FROM clock_timestamp() - t0) * 1000, failed);
  END LOOP;
END $$;

SELECT kspike.run(v.variant, t.tbl)
FROM kspike.variants v, (VALUES ('si_asis'), ('si_full')) t(tbl) ORDER BY v.variant, t.tbl;

-- Zero-result rates over real (non-probe) queries: by distinct query and by event.
SELECT t.tbl, t.variant,
       count(*) AS queries,
       count(*) FILTER (WHERE NOT EXISTS (SELECT 1 FROM kspike.hits h WHERE h.variant = t.variant AND h.tbl = t.tbl AND h.qid = t.qid)) AS zero_q,
       round(100.0 * count(*) FILTER (WHERE NOT EXISTS (SELECT 1 FROM kspike.hits h WHERE h.variant = t.variant AND h.tbl = t.tbl AND h.qid = t.qid)) / count(*), 1) AS zero_q_pct,
       round(100.0 * sum(q.events) FILTER (WHERE NOT EXISTS (SELECT 1 FROM kspike.hits h WHERE h.variant = t.variant AND h.tbl = t.tbl AND h.qid = t.qid)) / sum(q.events), 1) AS zero_ev_pct,
       count(*) FILTER (WHERE t.err) AS errors
FROM kspike.timing t JOIN kspike.queries q USING (qid)
WHERE NOT q.probe
GROUP BY 1, 2 ORDER BY 1, 2;
