\set qn random(1, 2000)
\set tn random(:tlo, :thi)
SELECT quote_literal(id) AS tid FROM mt.tenants WHERE n = :tn \gset
SELECT quote_literal(q) AS ql, quote_literal(tsq) AS tsql FROM mt.bench_queries WHERE i = :qn \gset
BEGIN;
SELECT set_config('app.current_tenant_id', :tid, true);
SELECT collection_name, collection_id, record_id, display_value, ts_rank(search_vector, replace(plainto_tsquery('simple', :ql)::text, '&', '|')::tsquery) AS rank FROM mt.si_ts WHERE tenant_id = :tid AND search_vector @@ replace(plainto_tsquery('simple', :ql)::text, '&', '|')::tsquery ORDER BY rank DESC, collection_name, record_id LIMIT 100 OFFSET 0;
COMMIT;
