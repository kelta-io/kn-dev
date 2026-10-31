\set qn random(1, 2000)
\set tn random(:tlo, :thi)
SELECT quote_literal(id) AS tid FROM mt.tenants WHERE n = :tn \gset
SELECT quote_literal(q) AS ql, quote_literal(tsq) AS tsql FROM mt.bench_queries WHERE i = :qn \gset
BEGIN;
SELECT set_config('app.current_tenant_id', :tid, true);
SELECT 1;
COMMIT;
