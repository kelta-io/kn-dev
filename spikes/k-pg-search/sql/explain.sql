-- Plans under RLS. Runs as kn_app (FORCE RLS applies) or as the superuser (RLS bypassed).
-- psql variables: :policy (label only), :tid (tenant id), :word. Each query runs in its own
-- transaction so an error is recorded and the next query still runs.
\set ON_ERROR_STOP off
\pset pager off
SET paradedb.planner_warnings = off;
\echo '######## policy shape:' :policy ' tenant:' :tid ' word:' :word
\echo '--- [ts today] explicit tenant predicate (the reference SEARCH_QUERY)'
BEGIN; SELECT set_config('app.current_tenant_id', :'tid', true) \g /dev/null
EXPLAIN (ANALYZE, BUFFERS, COSTS OFF)
SELECT collection_name, collection_id, record_id, display_value,
       ts_rank(search_vector, to_tsquery('simple', :'word' || ':*')) AS rank
FROM mt.si_ts
WHERE tenant_id = :'tid' AND search_vector @@ to_tsquery('simple', :'word' || ':*')
ORDER BY rank DESC, collection_name, record_id LIMIT 100 OFFSET 0;
COMMIT;
\echo '--- [bm25] RLS only'
BEGIN; SELECT set_config('app.current_tenant_id', :'tid', true) \g /dev/null
EXPLAIN (ANALYZE, BUFFERS, COSTS OFF)
SELECT collection_name, collection_id, record_id, display_value, pdb.score(id) AS rank
FROM mt.si_bm25 WHERE search_content ||| :'word'
ORDER BY pdb.score(id) DESC, collection_name, record_id LIMIT 100;
COMMIT;
\echo '--- [bm25] explicit tenant predicate as a ParadeDB term (tenant_id === $t)'
BEGIN; SELECT set_config('app.current_tenant_id', :'tid', true) \g /dev/null
EXPLAIN (ANALYZE, BUFFERS, COSTS OFF)
SELECT collection_name, collection_id, record_id, display_value, pdb.score(id) AS rank
FROM mt.si_bm25 WHERE tenant_id === :'tid' AND search_content ||| :'word'
ORDER BY pdb.score(id) DESC, collection_name, record_id LIMIT 100;
COMMIT;
\echo '--- [bm25] explicit tenant predicate as plain SQL (tenant_id = $t)'
BEGIN; SELECT set_config('app.current_tenant_id', :'tid', true) \g /dev/null
EXPLAIN (ANALYZE, BUFFERS, COSTS OFF)
SELECT collection_name, collection_id, record_id, display_value, pdb.score(id) AS rank
FROM mt.si_bm25 WHERE tenant_id = :'tid' AND search_content ||| :'word'
ORDER BY pdb.score(id) DESC, collection_name, record_id LIMIT 100;
COMMIT;
