-- RLS checks for pg_search on mt.si_bm25 (1M rows, 1,000 tenants). Runs as the superuser,
-- which computes ground truth with RLS bypassed; every tenant read runs as kn_app via
-- SET LOCAL ROLE, so FORCE RLS applies. Table shape: single tenant policy (spike a role split).
\set ON_ERROR_STOP on
\pset pager off
SET paradedb.planner_warnings = off;
DROP TABLE IF EXISTS public.rls_checks;
CREATE TABLE public.rls_checks (n serial, check_name text, pass boolean, detail text);
GRANT ALL ON public.rls_checks, public.rls_checks_n_seq TO PUBLIC;
-- Start from the extension's default privileges (EXECUTE for PUBLIC), so R10 sees the default.
DO $$
DECLARE f regprocedure;
BEGIN
  FOR f IN SELECT p.oid::regprocedure FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace
           WHERE n.nspname IN ('paradedb', 'pdb') AND pg_get_function_identity_arguments(p.oid) ~ 'regclass'
  LOOP
    EXECUTE format('GRANT EXECUTE ON FUNCTION %s TO PUBLIC', f);
  END LOOP;
END $$;
SELECT id AS a FROM mt.tenants WHERE n = 1 \gset
SELECT id AS b FROM mt.tenants WHERE n = 2 \gset
SELECT id AS c FROM mt.tenants WHERE n = 700 \gset
\set w 'cells'
-- ground truth (superuser, no RLS)
SELECT count(*) AS truth_a FROM mt.si_bm25 WHERE tenant_id = :'a' AND search_content ||| :'w' \gset
SELECT count(*) AS truth_b FROM mt.si_bm25 WHERE tenant_id = :'b' AND search_content ||| :'w' \gset
SELECT count(*) AS truth_all FROM mt.si_bm25 WHERE search_content ||| :'w' \gset
SELECT count(*) AS rows_a FROM mt.si_bm25 WHERE tenant_id = :'a' \gset

-- R1/R2: RLS only, TopK path with pdb.score; every match of the bound tenant, nothing else.
BEGIN; SET LOCAL ROLE kn_app; SELECT set_config('app.current_tenant_id', :'a', true) \g /dev/null
SELECT count(*) AS got, count(*) FILTER (WHERE tenant_id <> :'a') AS foreign_rows
FROM (SELECT tenant_id FROM mt.si_bm25 WHERE search_content ||| :'w'
      ORDER BY pdb.score(id) DESC, collection_name, record_id LIMIT 1000000) s \gset
INSERT INTO rls_checks (check_name, pass, detail) VALUES ('R1 bound A, RLS only, TopK + pdb.score: exactly A''s matches',
  :got = :truth_a AND :foreign_rows = 0, format('got %s of %s, foreign %s', :got, :truth_a, :foreign_rows));
COMMIT;
BEGIN; SET LOCAL ROLE kn_app; SELECT set_config('app.current_tenant_id', :'b', true) \g /dev/null
SELECT count(*) AS got, count(*) FILTER (WHERE tenant_id <> :'b') AS foreign_rows
FROM (SELECT tenant_id FROM mt.si_bm25 WHERE search_content ||| :'w'
      ORDER BY pdb.score(id) DESC, collection_name, record_id LIMIT 1000000) s \gset
INSERT INTO rls_checks (check_name, pass, detail) VALUES ('R2 bound B, RLS only: exactly B''s matches',
  :got = :truth_b AND :foreign_rows = 0, format('got %s of %s, foreign %s', :got, :truth_b, :foreign_rows));
COMMIT;
-- R3/R4: combined with an explicit tenant predicate (ParadeDB term form, the one that plans).
BEGIN; SET LOCAL ROLE kn_app; SELECT set_config('app.current_tenant_id', :'a', true) \g /dev/null
SELECT count(*) AS got FROM (SELECT 1 FROM mt.si_bm25 WHERE tenant_id === :'b' AND search_content ||| :'w'
      ORDER BY pdb.score(id) DESC LIMIT 1000000) s \gset
INSERT INTO rls_checks (check_name, pass, detail) VALUES ('R3 bound A, explicit tenant_id === B: zero rows', :got = 0, format('got %s', :got));
SELECT count(*) AS got FROM (SELECT 1 FROM mt.si_bm25 WHERE tenant_id === :'a' AND search_content ||| :'w'
      ORDER BY pdb.score(id) DESC LIMIT 1000000) s \gset
INSERT INTO rls_checks (check_name, pass, detail) VALUES ('R4 bound A, explicit tenant_id === A: all of A''s matches', :got = :truth_a, format('got %s of %s', :got, :truth_a));
COMMIT;
-- R5: other query entry points: query parser, pdb.all(), count(*) aggregate path, pdb.agg.
BEGIN; SET LOCAL ROLE kn_app; SELECT set_config('app.current_tenant_id', :'a', true) \g /dev/null
SELECT count(*) AS got FROM mt.si_bm25 WHERE id @@@ pdb.parse('search_content:' || :'w') \gset
INSERT INTO rls_checks (check_name, pass, detail) VALUES ('R5a bound A, @@@ pdb.parse(...) count: A only', :got = :truth_a, format('got %s of %s', :got, :truth_a));
SELECT count(*) AS got FROM mt.si_bm25 WHERE id @@@ pdb.parse('tenant_id:' || :'b') \gset
INSERT INTO rls_checks (check_name, pass, detail) VALUES ('R5b bound A, @@@ pdb.parse(tenant_id:B): zero rows', :got = 0, format('got %s', :got));
SELECT count(*) AS got FROM mt.si_bm25 WHERE id @@@ pdb.all() \gset
INSERT INTO rls_checks (check_name, pass, detail) VALUES ('R5c bound A, id @@@ pdb.all() count: A''s row count', :got = :rows_a, format('got %s of %s', :got, :rows_a));
SELECT (pdb.agg('{"value_count": {"field": "tenant_id"}}'::jsonb)->>'value')::numeric::bigint AS got
FROM mt.si_bm25 WHERE search_content ||| :'w' \gset
INSERT INTO rls_checks (check_name, pass, detail) VALUES ('R5d bound A, pdb.agg in a query: A only', :got = :truth_a, format('got %s of %s', :got, :truth_a));
COMMIT;
-- R6/R7: no binding. Fresh session value is NULL; a recycled one is '' (spike a 4/5.2).
BEGIN; SET LOCAL ROLE kn_app;
SELECT count(*) AS got FROM mt.si_bm25 WHERE search_content ||| :'w' \gset
INSERT INTO rls_checks (check_name, pass, detail) VALUES ('R6 unbound (NULL): zero rows', :got = 0, format('got %s', :got));
COMMIT;
BEGIN; SET LOCAL ROLE kn_app; SELECT set_config('app.current_tenant_id', '', true) \g /dev/null
SELECT count(*) AS got FROM mt.si_bm25 WHERE search_content ||| :'w' \gset
INSERT INTO rls_checks (check_name, pass, detail) VALUES ('R7 bound '''' (recycled session), single policy: zero rows (fails closed)', :got = 0, format('got %s', :got));
COMMIT;
-- R8: write path. WITH CHECK refuses a row for another tenant.
BEGIN; SET LOCAL ROLE kn_app; SELECT set_config('app.current_tenant_id', :'a', true) \g /dev/null
\set ON_ERROR_STOP off
INSERT INTO mt.si_bm25 (id, tenant_id, collection_id, collection_name, record_id, search_content)
VALUES (gen_random_uuid()::text, :'b', gen_random_uuid()::text, 'notes', gen_random_uuid()::text, 'cross tenant write');
\set ON_ERROR_STOP on
ROLLBACK;
INSERT INTO rls_checks (check_name, pass, detail) VALUES ('R8 bound A, INSERT a B row: refused (42501)', :'LAST_ERROR_SQLSTATE' = '42501', 'SQLSTATE ' || :'LAST_ERROR_SQLSTATE');

-- R9: the reference policy pair (tenant_isolation OR admin_bypass). pg_search declines its
-- scan; the search runs as a per-row filter on a seq scan. Still correct, but slow, and
-- pdb.score errors whenever a row matches.
CREATE POLICY admin_bypass ON mt.si_bm25 USING ((current_setting('app.current_tenant_id'::text, true) = ''::text));
BEGIN; SET LOCAL ROLE kn_app; SELECT set_config('app.current_tenant_id', :'a', true) \g /dev/null
SELECT count(*) AS got, count(*) FILTER (WHERE tenant_id <> :'a') AS foreign_rows FROM mt.si_bm25 WHERE search_content ||| :'w' \gset
INSERT INTO rls_checks (check_name, pass, detail) VALUES ('R9a reference pair, bound A: exactly A''s matches (seq-scan fallback)',
  :got = :truth_a AND :foreign_rows = 0, format('got %s of %s, foreign %s', :got, :truth_a, :foreign_rows));
COMMIT;
BEGIN; SET LOCAL ROLE kn_app; SELECT set_config('app.current_tenant_id', :'a', true) \g /dev/null
\set ON_ERROR_STOP off
SELECT id FROM mt.si_bm25 WHERE search_content ||| :'w' ORDER BY pdb.score(id) DESC LIMIT 10 \g /dev/null
\set ON_ERROR_STOP on
ROLLBACK;
INSERT INTO rls_checks (check_name, pass, detail) VALUES ('R9b reference pair, bound A, ORDER BY pdb.score: the query errors, no rows leak',
  :'LAST_ERROR_SQLSTATE' <> '00000', 'SQLSTATE ' || :'LAST_ERROR_SQLSTATE');
DROP POLICY admin_bypass ON mt.si_bm25;

-- R10: index-level SQL functions read the index directly, under no RLS at all.
-- Plant one document with a unique word in tenant A, then ask from tenant C.
DELETE FROM mt.si_bm25 WHERE id = '00000000-0000-4000-8000-00000000beef';
INSERT INTO mt.si_bm25 (id, tenant_id, collection_id, collection_name, record_id, search_content)
VALUES ('00000000-0000-4000-8000-00000000beef', :'a', gen_random_uuid()::text, 'notes', gen_random_uuid()::text, 'board minutes zqxsecretmerger');
BEGIN; SET LOCAL ROLE kn_app; SELECT set_config('app.current_tenant_id', :'c', true) \g /dev/null
SELECT count(*) AS got FROM mt.si_bm25 WHERE search_content ||| 'zqxsecretmerger' \gset
INSERT INTO rls_checks (check_name, pass, detail) VALUES ('R10a bound C, normal search for A''s secret word: zero rows', :got = 0, format('got %s', :got));
SELECT (paradedb.aggregate('mt.si_bm25_idx', paradedb.term('search_content', 'zqxsecretmerger'),
        '{"n": {"value_count": {"field": "tenant_id"}}}'::json)->'n'->>'value')::numeric::bigint AS got \gset
INSERT INTO rls_checks (check_name, pass, detail) VALUES ('R10b bound C, paradedb.aggregate(index, term) sees A''s secret word (LEAK if it counts 1)', :got = 0, format('counted %s', :got));
SELECT jsonb_array_length(paradedb.aggregate('mt.si_bm25_idx', paradedb.all(),
        '{"t": {"terms": {"field": "tenant_id", "size": 2000}}}'::json)->'t'->'buckets') AS got \gset
INSERT INTO rls_checks (check_name, pass, detail) VALUES ('R10c bound C, paradedb.aggregate terms(tenant_id): tenants visible (LEAK if > 1)', :got <= 1, format('saw %s tenant ids', :got));
SELECT sum(num_docs)::bigint AS got FROM paradedb.index_info('mt.si_bm25_idx', false) \gset
INSERT INTO rls_checks (check_name, pass, detail) VALUES ('R10d bound C, paradedb.index_info: whole-index doc count visible (LEAK if > C''s rows)', :got <= 300, format('saw %s docs', :got));
COMMIT;

-- R11: mitigation. Revoke the index-level functions from PUBLIC; the search operators keep working.
DO $$
DECLARE f regprocedure;
BEGIN
  FOR f IN SELECT p.oid::regprocedure FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace
           WHERE n.nspname IN ('paradedb', 'pdb') AND pg_get_function_identity_arguments(p.oid) ~ 'regclass'
             AND p.proname <> 'with_index'
  LOOP
    EXECUTE format('REVOKE EXECUTE ON FUNCTION %s FROM PUBLIC', f);
  END LOOP;
END $$;
BEGIN; SET LOCAL ROLE kn_app; SELECT set_config('app.current_tenant_id', :'c', true) \g /dev/null
\set ON_ERROR_STOP off
SELECT paradedb.aggregate('mt.si_bm25_idx', paradedb.all(), '{"t": {"terms": {"field": "tenant_id"}}}'::json) \g /dev/null
\set ON_ERROR_STOP on
ROLLBACK;
INSERT INTO rls_checks (check_name, pass, detail) VALUES ('R11a after REVOKE: paradedb.aggregate refused (42501)', :'LAST_ERROR_SQLSTATE' = '42501', 'SQLSTATE ' || :'LAST_ERROR_SQLSTATE');
BEGIN; SET LOCAL ROLE kn_app; SELECT set_config('app.current_tenant_id', :'a', true) \g /dev/null
SELECT count(*) AS got FROM (SELECT 1 FROM mt.si_bm25 WHERE search_content ||| :'w' ORDER BY pdb.score(id) DESC LIMIT 1000000) s \gset
INSERT INTO rls_checks (check_name, pass, detail) VALUES ('R11b after REVOKE: normal search still works', :got = :truth_a, format('got %s of %s', :got, :truth_a));
COMMIT;

-- R12: BM25 statistics (IDF, average length) are per index, so other tenants' rows move a
-- tenant's scores. The reference API returns `rank`; this is a cross-tenant side channel.
SELECT w AS probe_word FROM (SELECT unnest(regexp_split_to_array(search_content, ' ')) AS w FROM mt.si_bm25
  WHERE tenant_id = :'c') x WHERE length(w) > 9 GROUP BY w ORDER BY count(*), w LIMIT 1 \gset
BEGIN; SET LOCAL ROLE kn_app; SELECT set_config('app.current_tenant_id', :'c', true) \g /dev/null
SELECT id AS probe_doc, pdb.score(id) AS score_before FROM mt.si_bm25 WHERE search_content ||| :'probe_word'
ORDER BY pdb.score(id) DESC, id LIMIT 1 \gset
COMMIT;
INSERT INTO mt.si_bm25 (id, tenant_id, collection_id, collection_name, record_id, search_content)
SELECT gen_random_uuid()::text, :'b', gen_random_uuid()::text, 'notes', gen_random_uuid()::text, :'probe_word' || ' report ' || g
FROM generate_series(1, 20000) g;
BEGIN; SET LOCAL ROLE kn_app; SELECT set_config('app.current_tenant_id', :'c', true) \g /dev/null
SELECT score AS score_after FROM (SELECT id, pdb.score(id) AS score FROM mt.si_bm25 WHERE search_content ||| :'probe_word'
  ORDER BY pdb.score(id) DESC, id LIMIT 100000) s WHERE id = :'probe_doc' \gset
INSERT INTO rls_checks (check_name, pass, detail) VALUES ('R12 tenant C''s score for its own doc unchanged by 20k B rows (side channel if it moves)',
  abs(:score_after - :score_before) < 1e-6, format('score %s -> %s', round(:score_before::numeric, 4), round(:score_after::numeric, 4)));
COMMIT;
DELETE FROM mt.si_bm25 WHERE search_content LIKE :'probe_word' || ' report %' OR id = '00000000-0000-4000-8000-00000000beef';
VACUUM mt.si_bm25;

SELECT n, CASE WHEN pass THEN 'PASS' ELSE 'FAIL' END AS result, check_name, detail FROM rls_checks ORDER BY n;
