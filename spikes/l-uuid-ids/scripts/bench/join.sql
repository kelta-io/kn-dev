\set r random(1, 10000)
SELECT count(*) FROM public.flow_execution e JOIN public.flow_step_log s ON s.execution_id = e.id WHERE e.flow_id = (SELECT flow_id FROM spike.sample WHERE n = :r);
