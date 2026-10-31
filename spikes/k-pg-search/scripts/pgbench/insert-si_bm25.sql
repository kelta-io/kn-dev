\set tn random(1, 1000)
\set ci random(1, 100000)
SELECT quote_literal(id) AS tid FROM mt.tenants WHERE n = :tn \gset
BEGIN;
SELECT set_config('app.current_tenant_id', :tid, true);
INSERT INTO mt.si_bm25 (id, tenant_id, collection_id, collection_name, record_id, display_value, search_content)
SELECT gen_random_uuid()::text, :tid, md5(:tid)::uuid::text, 'notes', gen_random_uuid()::text, left(search_content, 40), search_content
FROM mt.content_pool WHERE i = :ci
ON CONFLICT (tenant_id, collection_name, record_id) DO UPDATE
  SET display_value = EXCLUDED.display_value, search_content = EXCLUDED.search_content, updated_at = now();
COMMIT;
