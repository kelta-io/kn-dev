-- Production half, pg_search RLS on the prod-shaped data. LOCAL spike container only, after
-- scripts/prod-bm25.sh loaded kp.si_en_split. Run as the container superuser; tenant reads
-- run as kn_app (NOSUPERUSER, NOBYPASSRLS) under the single tenant policy (the only shape
-- that keeps the ParadeDB scan, §3.1), with SET LOCAL app.current_tenant_id.
\set ON_ERROR_STOP 1
ALTER TABLE kp.si_en_split ENABLE ROW LEVEL SECURITY;
ALTER TABLE kp.si_en_split FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON kp.si_en_split;
CREATE POLICY tenant_isolation ON kp.si_en_split USING (tenant_id = current_setting('app.current_tenant_id', true));
GRANT USAGE ON SCHEMA kp TO kn_app;
GRANT SELECT ON kp.si_en_split TO kn_app;
DROP TABLE IF EXISTS kp.probe, kp.rls_out;
-- per tenant: 10 words found only in other tenants, 10 frequent words it shares
CREATE TEMP TABLE w AS SELECT tenant_id, x AS word, count(*) n FROM kp.si_en_split,
       regexp_split_to_table(lower(search_content), '[^a-z]+') x WHERE length(x) >= 4 GROUP BY 1, 2;
CREATE INDEX ON w (word, tenant_id);
CREATE TEMP TABLE g AS SELECT word, sum(n) n, count(*) nt FROM w GROUP BY word;
CREATE TABLE kp.probe AS
SELECT * FROM (
  SELECT t.tenant_id, g.word, 'foreign' kind, row_number() OVER (PARTITION BY t.tenant_id ORDER BY g.n DESC, g.word) rn
  FROM (SELECT DISTINCT tenant_id FROM w) t CROSS JOIN (SELECT * FROM g ORDER BY n DESC LIMIT 2000) g
  WHERE NOT EXISTS (SELECT 1 FROM w x WHERE x.word = g.word AND x.tenant_id = t.tenant_id)) a WHERE rn <= 10
UNION ALL
SELECT * FROM (
  SELECT w.tenant_id, w.word, 'shared', row_number() OVER (PARTITION BY w.tenant_id ORDER BY w.n DESC, w.word) rn
  FROM w JOIN g USING (word) WHERE g.nt > 1) b WHERE rn <= 10;
ALTER TABLE kp.probe ADD COLUMN truth bigint;
UPDATE kp.probe p SET truth = (SELECT count(*) FROM kp.si_en_split s WHERE s.search_content ||| p.word AND s.tenant_id === p.tenant_id);
CREATE TABLE kp.rls_out (check_id text, kind text, seen bigint, foreign_rows bigint, truth bigint, ok bool);
GRANT SELECT ON kp.probe TO kn_app;
GRANT INSERT ON kp.rls_out TO kn_app;

BEGIN;
SET LOCAL ROLE kn_app;
DO $$
DECLARE p record; n bigint; nf bigint;
BEGIN
  FOR p IN SELECT * FROM kp.probe LOOP
    PERFORM set_config('app.current_tenant_id', p.tenant_id, true);
    SELECT count(*), count(*) FILTER (WHERE tenant_id <> p.tenant_id) INTO n, nf
    FROM kp.si_en_split WHERE search_content ||| p.word;
    INSERT INTO kp.rls_out VALUES ('B1 RLS only, count', p.kind, n, nf, p.truth, nf = 0 AND n = p.truth);
    SELECT count(*), count(*) FILTER (WHERE tenant_id <> p.tenant_id) INTO n, nf FROM (
      SELECT tenant_id FROM kp.si_en_split WHERE search_content ||| p.word
      ORDER BY pdb.score(id) DESC LIMIT 100) x;
    INSERT INTO kp.rls_out VALUES ('B2 RLS only, ranked TopK', p.kind, n, nf, least(p.truth, 100), nf = 0 AND n = least(p.truth, 100));
  END LOOP;
END $$;
COMMIT;
SELECT check_id, kind, count(*) probes, count(*) FILTER (WHERE ok) pass, sum(seen) seen, sum(foreign_rows) foreign_rows
FROM kp.rls_out GROUP BY 1, 2 ORDER BY 1, 2;

-- Index-level functions, bound to the smallest tenant
SELECT tenant_id AS small FROM kp.si_en_split GROUP BY 1 ORDER BY count(*), 1 LIMIT 1 \gset
SELECT word AS fword FROM kp.probe WHERE tenant_id = :'small' AND kind = 'foreign' ORDER BY rn LIMIT 1 \gset
SELECT indexrelid::regclass::text AS idx FROM pg_index WHERE indrelid = 'kp.si_en_split'::regclass AND indexrelid::regclass::text LIKE '%search_content%' \gset
BEGIN; SET LOCAL ROLE kn_app; SELECT set_config('app.current_tenant_id', :'small', true) \g /dev/null
SELECT count(*) AS b3_rows_visible FROM kp.si_en_split;
SELECT (paradedb.aggregate(:'idx', paradedb.term('search_content', :'fword'),
        '{"n": {"value_count": {"field": "id"}}}'::json)->'n'->>'value')::numeric::bigint AS b4_foreign_word_count_via_aggregate;
SELECT jsonb_array_length(paradedb.aggregate(:'idx', paradedb.all(),
        '{"t": {"terms": {"field": "tenant_id", "size": 2000}}}'::json)->'t'->'buckets') AS b5_tenant_ids_visible;
SELECT sum(num_docs)::bigint AS b6_index_docs_visible FROM paradedb.index_info(:'idx', false);
COMMIT;
DO $$
DECLARE f regprocedure;
BEGIN
  FOR f IN SELECT p.oid::regprocedure FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace
           WHERE n.nspname IN ('paradedb', 'pdb') AND pg_get_function_identity_arguments(p.oid) ~ 'regclass'
             AND p.proname <> 'with_index'
  LOOP EXECUTE format('REVOKE EXECUTE ON FUNCTION %s FROM PUBLIC', f); END LOOP;
END $$;
BEGIN; SET LOCAL ROLE kn_app; SELECT set_config('app.current_tenant_id', :'small', true) \g /dev/null
\set ON_ERROR_STOP off
SELECT paradedb.aggregate(:'idx', paradedb.all(), '{"t": {"terms": {"field": "tenant_id"}}}'::json) \g /dev/null
\set ON_ERROR_STOP on
ROLLBACK;
SELECT :'LAST_ERROR_SQLSTATE' AS b7_after_revoke_sqlstate;
