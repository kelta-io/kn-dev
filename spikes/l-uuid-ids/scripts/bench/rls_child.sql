\set r random(1, 10000)
BEGIN;
SELECT set_config('app.current_tenant_id', (SELECT tenant_id::text FROM spike.sample WHERE n = :r), true);
SELECT id, state_id, status FROM public.flow_step_log WHERE execution_id = (SELECT exec_id FROM spike.sample WHERE n = :r);
COMMIT;
