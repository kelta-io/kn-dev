\set r random(1, 10000)
SELECT id, tenant_id, flow_id, status, started_at FROM public.flow_execution WHERE id = (SELECT exec_id FROM spike.sample WHERE n = :r);
