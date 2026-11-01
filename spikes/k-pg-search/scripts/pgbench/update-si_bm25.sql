\set k random(1, 999997)
\set ci random(1, 100000)
SELECT quote_literal(t.id) AS tid, quote_literal(b.collection_name) AS cn, quote_literal(md5('rec-' || b.k)::uuid::text) AS rid,
       quote_literal(md5('doc-' || b.k)::uuid::text) AS did
FROM mt.base b JOIN mt.tenants t ON t.n = b.tenant_n WHERE b.k = :k \gset
BEGIN;
SELECT set_config('app.current_tenant_id', :tid, true);
INSERT INTO mt.si_bm25 (id, tenant_id, collection_id, collection_name, record_id, display_value, search_content)
SELECT gen_random_uuid()::text, :tid, md5(:tid)::uuid::text, :cn, :rid, left(search_content, 40), search_content
FROM mt.content_pool WHERE i = :ci
ON CONFLICT (tenant_id, collection_name, record_id) DO UPDATE
  SET display_value = EXCLUDED.display_value, search_content = EXCLUDED.search_content, updated_at = now();
COMMIT;
