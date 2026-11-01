\set qn random(1, 2000)
\set k random(1, 999997)
SELECT quote_literal(t.id) AS tid FROM mt.base b JOIN mt.tenants t ON t.n = b.tenant_n WHERE b.k = :k \gset
SELECT quote_literal(q) AS ql, quote_literal(tsq) AS tsql FROM mt.bench_queries WHERE i = :qn \gset
BEGIN;
SELECT set_config('app.current_tenant_id', :tid, true);
SELECT collection_name, collection_id, record_id, display_value, pdb.score(id) AS rank FROM mt.si_bm25 WHERE tenant_id === :tid AND search_content ||| :ql ORDER BY pdb.score(id) DESC, collection_name, record_id LIMIT 100;
COMMIT;
