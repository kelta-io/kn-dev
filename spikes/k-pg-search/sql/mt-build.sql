-- Loads the three tables and builds the full-text indexes, timing each step. Runs as kn_app.
-- The load is platform work: bind '' the way the reference platform path does, so the
-- reference admin_bypass policy admits rows of every tenant.
SELECT set_config('app.current_tenant_id', '', false);
CREATE VIEW mt.rows AS
SELECT md5('doc-' || b.k)::uuid::text AS id, t.id AS tenant_id,
       md5(t.id || b.collection_name)::uuid::text AS collection_id, b.collection_name,
       md5('rec-' || b.k)::uuid::text AS record_id,
       array_to_string((regexp_split_to_array(b.search_content, ' '))[1:3], ' ') AS display_value,
       b.search_content
FROM mt.base b JOIN mt.tenants t ON t.n = b.tenant_n;
CREATE TABLE mt.build_timing (step text PRIMARY KEY, ms float8);
CREATE FUNCTION mt.timed(step text, stmt text) RETURNS float8 LANGUAGE plpgsql AS $$
DECLARE t0 timestamptz := clock_timestamp(); ms float8;
BEGIN
  EXECUTE stmt;
  ms := extract(epoch FROM clock_timestamp() - t0) * 1000;
  INSERT INTO mt.build_timing VALUES (step, ms);
  RETURN round(ms::numeric, 0);
END $$;
\echo '== load and build (each step runs alone, in order)'
SELECT mt.timed('load si_none (no FTS)', 'INSERT INTO mt.si_none (id, tenant_id, collection_id, collection_name, record_id, display_value, search_content) SELECT * FROM mt.rows');
SELECT mt.timed('load si_ts (trigger computes tsvector)', 'INSERT INTO mt.si_ts (id, tenant_id, collection_id, collection_name, record_id, display_value, search_content) SELECT * FROM mt.rows');
SELECT mt.timed('build GIN on si_ts.search_vector', 'CREATE INDEX si_ts_vector_gin ON mt.si_ts USING gin (search_vector)');
SELECT mt.timed('load si_bm25 (no FTS)', 'INSERT INTO mt.si_bm25 (id, tenant_id, collection_id, collection_name, record_id, display_value, search_content) SELECT * FROM mt.rows');
-- tenant_id, collection_name and record_id use the literal tokenizer so the tenant filter
-- and the reference tie-break (collection_name, record_id) push down into the index scan.
SELECT mt.timed('build BM25 on si_bm25', $$CREATE INDEX si_bm25_idx ON mt.si_bm25 USING bm25
  (id, search_content, (tenant_id::pdb.literal), (collection_name::pdb.literal), (record_id::pdb.literal))$$);
VACUUM ANALYZE mt.si_none;
VACUUM ANALYZE mt.si_ts;
VACUUM ANALYZE mt.si_bm25;
SELECT step, round(ms::numeric) AS ms FROM mt.build_timing ORDER BY ms DESC;
\echo '== sizes (MiB)'
SELECT c.relname AS relation, i.indrelid::regclass AS on_table,
       round(pg_relation_size(c.oid) / 1048576.0, 1) AS mib
FROM pg_class c LEFT JOIN pg_index i ON i.indexrelid = c.oid
JOIN pg_namespace n ON n.oid = c.relnamespace AND n.nspname = 'mt'
WHERE c.relname ~ '^si_' AND c.relkind IN ('r', 'i') ORDER BY c.relname;
SELECT relname AS table, round(pg_table_size(oid) / 1048576.0, 1) AS heap_toast_mib,
       round(pg_indexes_size(oid) / 1048576.0, 1) AS all_indexes_mib,
       round(pg_total_relation_size(oid) / 1048576.0, 1) AS total_mib
FROM pg_class WHERE relnamespace = 'mt'::regnamespace AND relname IN ('si_none', 'si_ts', 'si_bm25') ORDER BY 1;
SELECT set_config('app.current_tenant_id', NULL, false);
