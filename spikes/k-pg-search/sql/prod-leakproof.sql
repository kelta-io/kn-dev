-- Production half, leakproof `@@` test. Run as superuser on `spike_k`, after prod-latency.sql
-- (prep) and prod-rls-prep.sql. Every block marks pg_catalog.ts_match_vq LEAKPROOF inside a
-- transaction, switches to kn_spike_k_app (NOBYPASSRLS, prod policy pair) with SET LOCAL ROLE,
-- binds the tenant with SET LOCAL, measures, and ROLLS BACK, so the catalog is never changed.
-- Each block ends by showing proleakproof = f. Without LEAKPROOF, `@@` waits for the RLS quals
-- and the GIN index is unusable.
--   L0/L1  plan for the largest tenant, without / with LEAKPROOF
--   L2     the latency bench of prod-latency.sql, with LEAKPROOF
--   L3     R1/R2/R4 of prod-rls.sql, with LEAKPROOF

-- ===== L0/L1 =====
\o /dev/null
SELECT tenant_id AS t1 FROM kspike.bench_tenants WHERE rk = 1 \gset
SELECT tenant_id AS t4 FROM kspike.bench_tenants WHERE rk = 4 \gset
SELECT q AS w FROM kspike.bench_q b JOIN kspike.bench_tenants t USING (tenant_id) WHERE t.rk = 1 AND b.qno = 1 \gset
\o
\echo == L0 baseline, SET ROLE app, tenant rank 1
BEGIN;
SET LOCAL ROLE kn_spike_k_app;
\o /dev/null
SELECT set_config('app.current_tenant_id', :'t1', true);
\o
EXPLAIN (ANALYZE, COSTS OFF, TIMING OFF, SUMMARY ON)
SELECT collection_name, record_id FROM kspike.si_full WHERE tenant_id = :'t1' AND tsv_simple @@ to_tsquery('simple', kspike.build_ts_query(:'w')) LIMIT 100;
ROLLBACK;
\echo == L1 ts_match_vq LEAKPROOF (rolled back), SET ROLE app, tenant rank 1
BEGIN;
ALTER FUNCTION pg_catalog.ts_match_vq(tsvector, tsquery) LEAKPROOF;
SET LOCAL ROLE kn_spike_k_app;
\o /dev/null
SELECT set_config('app.current_tenant_id', :'t1', true);
\o
EXPLAIN (ANALYZE, COSTS OFF, TIMING OFF, SUMMARY ON)
SELECT collection_name, record_id FROM kspike.si_full WHERE tenant_id = :'t1' AND tsv_simple @@ to_tsquery('simple', kspike.build_ts_query(:'w')) LIMIT 100;
SELECT count(*) AS leak_rows FROM kspike.si_full WHERE tsv_simple @@ to_tsquery('simple', kspike.build_ts_query(:'w')) AND tenant_id <> :'t1';
\o /dev/null
SELECT set_config('app.current_tenant_id', :'t4', true);
\o
SELECT count(*) AS t4_bound_rows_of_t1 FROM kspike.si_full WHERE tenant_id = :'t1';
ROLLBACK;
SELECT proleakproof AS leakproof_after_rollback FROM pg_proc WHERE oid = 'pg_catalog.ts_match_vq(tsvector,tsquery)'::regprocedure;

-- ===== L2 =====
\set ON_ERROR_STOP 1
\o /dev/null
SELECT tenant_id AS t1 FROM kspike.bench_tenants WHERE rk = 1 \gset
SELECT tenant_id AS t2 FROM kspike.bench_tenants WHERE rk = 2 \gset
SELECT tenant_id AS t3 FROM kspike.bench_tenants WHERE rk = 3 \gset
SELECT tenant_id AS t4 FROM kspike.bench_tenants WHERE rk = 4 \gset
\o
CREATE TEMP TABLE res (rk int, variant text, qno bigint, ms float8, nrows bigint);
GRANT ALL ON res TO kn_spike_k_app;
BEGIN;
ALTER FUNCTION pg_catalog.ts_match_vq(tsvector, tsquery) LEAKPROOF;
SET LOCAL ROLE kn_spike_k_app;
\o /dev/null
SELECT set_config('app.current_tenant_id', :'t1', true);
INSERT INTO res SELECT 1, v, b.* FROM unnest(ARRAY['today_asis','today_full','split_or','split_bm25']) v, kspike.bench(:'t1', v) b;
SELECT set_config('app.current_tenant_id', :'t2', true);
INSERT INTO res SELECT 2, v, b.* FROM unnest(ARRAY['today_asis','today_full','split_or','split_bm25']) v, kspike.bench(:'t2', v) b;
SELECT set_config('app.current_tenant_id', :'t3', true);
INSERT INTO res SELECT 3, v, b.* FROM unnest(ARRAY['today_asis','today_full','split_or','split_bm25']) v, kspike.bench(:'t3', v) b;
SELECT set_config('app.current_tenant_id', :'t4', true);
INSERT INTO res SELECT 4, v, b.* FROM unnest(ARRAY['today_asis','today_full','split_or','split_bm25']) v, kspike.bench(:'t4', v) b;
\o
SELECT current_user AS ran_as, current_setting('app.current_tenant_id') = :'t4' AS bound_to_t4;
SELECT r.rk AS tenant_rank, t.full_rows, t.asis_rows, r.variant,
       round(percentile_cont(0.5) WITHIN GROUP (ORDER BY ms)::numeric, 2) AS p50_ms,
       round(percentile_cont(0.95) WITHIN GROUP (ORDER BY ms)::numeric, 2) AS p95_ms,
       round(max(ms)::numeric, 2) AS max_ms,
       round(avg(nrows)::numeric, 1) AS avg_hits, count(*) FILTER (WHERE nrows = 0) AS zero
FROM res r JOIN kspike.bench_tenants t USING (rk) GROUP BY 1, 2, 3, 4 ORDER BY 1, 4;
ROLLBACK;
SELECT proleakproof AS leakproof_after_rollback FROM pg_proc WHERE oid = 'pg_catalog.ts_match_vq(tsvector,tsquery)'::regprocedure;
SELECT count(*) AS rows_after_rollback FROM res;

-- ===== L3 =====
\set ON_ERROR_STOP 1
CREATE TEMP TABLE lres (check_id text, kind text, n bigint, nf bigint, ok boolean);
GRANT ALL ON lres TO kn_spike_k_app;
BEGIN;
ALTER FUNCTION pg_catalog.ts_match_vq(tsvector, tsquery) LEAKPROOF;
SET LOCAL ROLE kn_spike_k_app;
DO $$
DECLARE p record; n bigint; nf bigint; tq tsquery;
BEGIN
  FOR p IN SELECT e.* FROM kspike.rls_expect e LOOP
    PERFORM set_config('app.current_tenant_id', p.tenant_id, true);
    tq := kspike.split_q(p.term);
    SELECT count(*), count(*) FILTER (WHERE tenant_id <> p.tenant_id) INTO n, nf FROM kspike.si_full WHERE tsv_split @@ tq;
    INSERT INTO lres VALUES ('R1L split_or, RLS only', p.kind, n, nf, nf = 0 AND n = p.own_full);
    SELECT count(*), count(*) FILTER (WHERE tenant_id <> p.tenant_id) INTO n, nf FROM (
      SELECT tenant_id FROM kspike.si_full WHERE tsv_split @@ tq
      ORDER BY ts_rank(tsv_split, tq, 1) DESC, collection_name, record_id LIMIT 100) x;
    INSERT INTO lres VALUES ('R2L split_or ranked', p.kind, n, nf, nf = 0 AND n = least(p.own_full, 100));
    SELECT count(*), count(*) FILTER (WHERE tenant_id <> p.tenant_id) INTO n, nf
    FROM public.search_index WHERE search_vector @@ to_tsquery('simple', kspike.build_ts_query(p.term));
    INSERT INTO lres VALUES ('R4L today (search_index)', p.kind, n, nf, nf = 0 AND n = p.own_today);
  END LOOP;
END $$;
SELECT current_user AS ran_as;
SELECT check_id, count(*) probes, count(*) FILTER (WHERE ok) pass, count(*) FILTER (WHERE NOT ok) fail,
       sum(n) rows_seen, sum(nf) foreign_rows FROM lres GROUP BY 1 ORDER BY 1;
\o /dev/null
SELECT set_config('app.current_tenant_id', (SELECT tenant_id FROM kspike.rls_tenants ORDER BY rk LIMIT 1), true);
\o
EXPLAIN (COSTS OFF) SELECT count(*) FROM kspike.si_full WHERE tsv_split @@ kspike.split_q('alpha');
ROLLBACK;
SELECT proleakproof AS leakproof_after_rollback FROM pg_proc WHERE oid = 'pg_catalog.ts_match_vq(tsvector,tsquery)'::regprocedure;
