-- Production half, latency. Prep runs as superuser (`spike_k`); the timed part runs as
-- kn_spike_k_app (NOBYPASSRLS, prod policy pair) with the tenant bound by SET LOCAL and the
-- explicit `tenant_id = ?` filter the reference query carries. Query pool per tenant: 30
-- one-word and 30 two-word queries, words sampled from that tenant's own indexed text
-- (alphabetic, >= 3 letters), so they hit like a real search box.
-- Usage:  psql -v role=prep -f sql/prod-latency.sql      (superuser)
--         psql -v role=run  -f sql/prod-latency.sql      (kn_spike_k_app)
\set ON_ERROR_STOP 1
\if :{?role}
\else
  \set role run
\endif
SELECT :'role' = 'prep' AS is_prep \gset
\if :is_prep
DROP TABLE IF EXISTS kspike.bench_q, kspike.bench_tenants;
CREATE TABLE kspike.bench_tenants AS
SELECT tenant_id, row_number() OVER (ORDER BY count(*) DESC) AS rk, count(*) AS full_rows,
       (SELECT count(*) FROM public.search_index s WHERE s.tenant_id = f.tenant_id) AS asis_rows
FROM kspike.si_full f GROUP BY tenant_id;
DELETE FROM kspike.bench_tenants WHERE rk > 4;
SELECT setseed(0.42);
CREATE TABLE kspike.bench_q AS
WITH words AS (
  SELECT f.tenant_id, w, random() AS r
  FROM kspike.si_full f JOIN kspike.bench_tenants USING (tenant_id),
       regexp_split_to_table(lower(kspike.split(f.search_content)), '\s+') w
  WHERE w ~ '^[a-z]{3,}$'),
pick AS (SELECT tenant_id, w, row_number() OVER (PARTITION BY tenant_id ORDER BY r) rn FROM words)
SELECT tenant_id, rn AS qno, w AS q FROM pick WHERE rn <= 30
UNION ALL
SELECT a.tenant_id, 30 + a.rn, a.w || ' ' || b.w FROM pick a JOIN pick b ON b.tenant_id = a.tenant_id AND b.rn = a.rn + 1000
WHERE a.rn <= 30;
GRANT SELECT ON kspike.bench_q, kspike.bench_tenants TO kn_spike_k_app;

-- Runs every query of one tenant through one variant: a warm-up pass, then a timed pass.
CREATE OR REPLACE FUNCTION kspike.bench(p_tenant text, p_variant text) RETURNS TABLE (qno bigint, ms float8, nrows bigint)
LANGUAGE plpgsql AS $$
DECLARE r record; t0 timestamptz; v_sql text; n bigint; pass int;
BEGIN
  v_sql := CASE p_variant
    WHEN 'today_asis' THEN $q$SELECT count(*) FROM (SELECT collection_name, record_id, ts_rank(search_vector, to_tsquery('simple', kspike.build_ts_query(%1$L))) AS rank
        FROM public.search_index WHERE tenant_id = %2$L AND search_vector @@ to_tsquery('simple', kspike.build_ts_query(%1$L))
        ORDER BY rank DESC, collection_name, record_id LIMIT 100) x$q$
    WHEN 'today_full' THEN $q$SELECT count(*) FROM (SELECT collection_name, record_id, ts_rank(tsv_simple, to_tsquery('simple', kspike.build_ts_query(%1$L))) AS rank
        FROM kspike.si_full WHERE tenant_id = %2$L AND tsv_simple @@ to_tsquery('simple', kspike.build_ts_query(%1$L))
        ORDER BY rank DESC, collection_name, record_id LIMIT 100) x$q$
    WHEN 'split_or' THEN $q$SELECT count(*) FROM (SELECT collection_name, record_id, ts_rank(tsv_split, kspike.split_q(%1$L), 1) AS rank
        FROM kspike.si_full WHERE tenant_id = %2$L AND tsv_split @@ kspike.split_q(%1$L)
        ORDER BY rank DESC, collection_name, record_id LIMIT 100) x$q$
    WHEN 'split_bm25' THEN $q$WITH n AS MATERIALIZED (SELECT count(*)::float8 AS n, avg(length(tsv_split))::float8 AS avgdl FROM kspike.si_full WHERE tenant_id = %2$L),
         w AS MATERIALIZED (SELECT l.lex, ln(1 + (n.n - d.df + 0.5) / (d.df + 0.5)) AS idf
               FROM kspike.lexemes(kspike.split_q(%1$L)) l(lex) CROSS JOIN n
               CROSS JOIN LATERAL (SELECT count(*)::float8 AS df FROM kspike.si_full
                                   WHERE tenant_id = %2$L AND tsv_split @@ quote_literal(l.lex)::tsquery) d WHERE d.df > 0)
        SELECT count(*) FROM (SELECT collection_name, record_id,
           (SELECT sum(w.idf * u.tf * 2.2 / (u.tf + 1.2 * (0.25 + 0.75 * length(s.tsv_split) / greatest(n.avgdl, 1))))
            FROM w JOIN LATERAL (SELECT coalesce(array_length(x.positions, 1), 1)::float8 AS tf
                                 FROM unnest(s.tsv_split) x WHERE x.lexeme = w.lex) u ON true, n) AS score
        FROM kspike.si_full s WHERE tenant_id = %2$L AND tsv_split @@ kspike.split_q(%1$L)
        ORDER BY score DESC, collection_name, record_id LIMIT 100) x$q$
  END;
  FOR pass IN 1..2 LOOP
    FOR r IN SELECT b.qno, b.q FROM kspike.bench_q b WHERE b.tenant_id = p_tenant ORDER BY b.qno LOOP
      t0 := clock_timestamp();
      EXECUTE format(v_sql, r.q, p_tenant) INTO n;
      IF pass = 2 THEN
        qno := r.qno; ms := extract(epoch FROM clock_timestamp() - t0) * 1000; nrows := n; RETURN NEXT;
      END IF;
    END LOOP;
  END LOOP;
END $$;
SELECT rk, full_rows, asis_rows, (SELECT count(*) FROM kspike.bench_q q WHERE q.tenant_id = t.tenant_id) AS queries
FROM kspike.bench_tenants t ORDER BY rk;
\else
-- Timed part, as the app role. One transaction per tenant: SET LOCAL binds the tenant.
\o /dev/null
SELECT tenant_id AS t1 FROM kspike.bench_tenants WHERE rk = 1 \gset
SELECT tenant_id AS t2 FROM kspike.bench_tenants WHERE rk = 2 \gset
SELECT tenant_id AS t3 FROM kspike.bench_tenants WHERE rk = 3 \gset
SELECT tenant_id AS t4 FROM kspike.bench_tenants WHERE rk = 4 \gset
\o
CREATE TEMP TABLE res (rk int, variant text, qno bigint, ms float8, nrows bigint);
BEGIN; SELECT set_config('app.current_tenant_id', :'t1', true) \gset
INSERT INTO res SELECT 1, v, b.* FROM unnest(ARRAY['today_asis','today_full','split_or','split_bm25']) v, kspike.bench(:'t1', v) b; COMMIT;
BEGIN; SELECT set_config('app.current_tenant_id', :'t2', true) \gset
INSERT INTO res SELECT 2, v, b.* FROM unnest(ARRAY['today_asis','today_full','split_or','split_bm25']) v, kspike.bench(:'t2', v) b; COMMIT;
BEGIN; SELECT set_config('app.current_tenant_id', :'t3', true) \gset
INSERT INTO res SELECT 3, v, b.* FROM unnest(ARRAY['today_asis','today_full','split_or','split_bm25']) v, kspike.bench(:'t3', v) b; COMMIT;
BEGIN; SELECT set_config('app.current_tenant_id', :'t4', true) \gset
INSERT INTO res SELECT 4, v, b.* FROM unnest(ARRAY['today_asis','today_full','split_or','split_bm25']) v, kspike.bench(:'t4', v) b; COMMIT;
SELECT r.rk AS tenant_rank, t.full_rows, t.asis_rows, r.variant,
       round(percentile_cont(0.5) WITHIN GROUP (ORDER BY ms)::numeric, 2) AS p50_ms,
       round(percentile_cont(0.95) WITHIN GROUP (ORDER BY ms)::numeric, 2) AS p95_ms,
       round(max(ms)::numeric, 2) AS max_ms,
       round(avg(nrows)::numeric, 1) AS avg_hits, count(*) FILTER (WHERE nrows = 0) AS zero
FROM res r JOIN kspike.bench_tenants t USING (rk) GROUP BY 1, 2, 3, 4 ORDER BY 1, 4;
\endif
