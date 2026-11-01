-- Recreate the benchmarked tables' policies with today's expression text unchanged
-- (`(tenant_id)::text = COALESCE(...)`, `(p.id)::text = (x.execution_id)::text`), on uuid columns.
\set ON_ERROR_STOP 1
DO $$
DECLARE r spike.saved_policy;
BEGIN
  FOR r IN SELECT * FROM spike.saved_policy
           WHERE nsp = 'public' AND rel IN ('setup_audit_trail', 'flow_step_log', 'flow_execution', 'email_template') LOOP
    EXECUTE format('DROP POLICY %I ON %I.%I', r.name, r.nsp, r.rel);
    EXECUTE spike.policy_sql(r, 'naive');
  END LOOP;
END $$;
