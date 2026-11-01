-- The kn-db target shape (spec C2): admin_bypass is dropped and only tenant_isolation remains,
-- so the policy alone decides index use. psql variable :step picks the action on the three
-- benchmarked tables:
--   drop_bypass      drop admin_bypass (keep the current tenant_isolation)
--   restore_bypass   re-create admin_bypass from spike.saved_policy (or from pg_policies of the template)
--   rewrite          re-create tenant_isolation in the uuid-indexable form
\set ON_ERROR_STOP 1
SELECT set_config('spike.step', :'step', false) IS NOT NULL AS step_set \gset
DO $$
DECLARE r record; sp spike.saved_policy; step text := current_setting('spike.step');
BEGIN
  IF step = 'drop_bypass' THEN
    CREATE TABLE IF NOT EXISTS spike.bypass_backup AS
      SELECT schemaname AS nsp, tablename AS rel, policyname AS name, permissive,
             (SELECT string_agg(quote_ident(x), ', ') FROM unnest(roles) x) AS roles, cmd, qual, with_check
      FROM pg_policies WHERE false;
    DELETE FROM spike.bypass_backup;
    INSERT INTO spike.bypass_backup
      SELECT schemaname, tablename, policyname, permissive, (SELECT string_agg(quote_ident(x), ', ') FROM unnest(roles) x), cmd, qual, with_check
      FROM pg_policies WHERE schemaname = 'public' AND policyname = 'admin_bypass'
        AND tablename IN ('setup_audit_trail', 'flow_step_log', 'flow_execution');
    FOR r IN SELECT * FROM spike.bypass_backup LOOP
      EXECUTE format('DROP POLICY %I ON %I.%I', r.name, r.nsp, r.rel);
    END LOOP;
  ELSIF step = 'restore_bypass' THEN
    FOR r IN SELECT * FROM spike.bypass_backup LOOP
      EXECUTE format('CREATE POLICY %I ON %I.%I AS %s FOR %s TO %s USING (%s)', r.name, r.nsp, r.rel, r.permissive, r.cmd, r.roles, r.qual);
    END LOOP;
  ELSIF step = 'rewrite' THEN
    FOR sp IN SELECT * FROM spike.saved_policy WHERE nsp = 'public' AND name = 'tenant_isolation'
             AND rel IN ('setup_audit_trail', 'flow_step_log', 'flow_execution') LOOP
      EXECUTE format('DROP POLICY %I ON %I.%I', sp.name, sp.nsp, sp.rel);
      EXECUTE spike.policy_sql(sp, 'rewrite');
    END LOOP;
  END IF;
END $$;
