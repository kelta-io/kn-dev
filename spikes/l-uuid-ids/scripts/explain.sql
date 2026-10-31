-- Plans for the benchmark queries with sample key n = 1 (works before and after conversion).
\set ON_ERROR_STOP 0
\pset footer off
\echo '== pk (flow_execution)'
EXPLAIN (ANALYZE, COSTS OFF, TIMING OFF) SELECT id, tenant_id, flow_id, status, started_at FROM public.flow_execution WHERE id = (SELECT exec_id FROM spike.sample WHERE n = 1);
\echo '== join (flow_execution x flow_step_log by flow)'
EXPLAIN (ANALYZE, COSTS OFF, TIMING OFF) SELECT count(*) FROM public.flow_execution e JOIN public.flow_step_log s ON s.execution_id = e.id WHERE e.flow_id = (SELECT flow_id FROM spike.sample WHERE n = 1);
\echo '== page (setup_audit_trail by tenant)'
EXPLAIN (ANALYZE, COSTS OFF, TIMING OFF) SELECT id, action, entity_type, entity_id, "timestamp" FROM public.setup_audit_trail WHERE tenant_id = (SELECT tenant_id FROM spike.sample WHERE n = 1) ORDER BY created_at DESC LIMIT 50;
SET ROLE kn_app;
BEGIN;
SELECT set_config('app.current_tenant_id', (SELECT tenant_id::text FROM spike.sample WHERE n = 1), true) IS NOT NULL AS bound;
\echo '== rls_page (setup_audit_trail, RLS only, as kn_app)'
EXPLAIN (ANALYZE, COSTS OFF, TIMING OFF) SELECT id, action, entity_type, entity_id, "timestamp" FROM public.setup_audit_trail ORDER BY created_at DESC LIMIT 50;
\echo '== rls_child (flow_step_log via the EXISTS child policy, as kn_app)'
EXPLAIN (ANALYZE, COSTS OFF, TIMING OFF) SELECT id, state_id, status FROM public.flow_step_log WHERE execution_id = (SELECT exec_id FROM spike.sample WHERE n = 1);
COMMIT;
RESET ROLE;
