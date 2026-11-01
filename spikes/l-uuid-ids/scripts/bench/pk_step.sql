\set r random(1, 10000)
SELECT id, execution_id, state_id, status FROM public.flow_step_log WHERE id = (SELECT step_id FROM spike.sample_step WHERE n = :r);
