-- Durable progress and aggregate results of an R39 revalidation.
CREATE TABLE defined_value_revalidation_job (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    org_node_id uuid NOT NULL,
    owner_id uuid NOT NULL,
    request jsonb NOT NULL,
    progress jsonb NOT NULL DEFAULT '{"pass":0,"unchanged":0,"fail":0,"failures":[]}'::jsonb,
    state text NOT NULL DEFAULT 'QUEUED' CHECK (state IN ('QUEUED', 'RUNNING', 'SUCCEEDED', 'FAILED')),
    error text,
    FOREIGN KEY (tenant_id, org_node_id) REFERENCES org_node (tenant_id, id)
);
CREATE INDEX defined_value_revalidation_job_node ON defined_value_revalidation_job (tenant_id, org_node_id, id);

-- The tenant policy and the node policy set, copied as 0330 does.
DO $tables$
DECLARE
 t text;
 p record;
BEGIN
 FOREACH t IN ARRAY ARRAY['defined_value_revalidation_job'] LOOP
  EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
  EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', t);
  EXECUTE format($q$CREATE POLICY tenant_isolation ON %I FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))$q$, t);
  FOR p IN SELECT policyname, cmd, roles, qual, with_check FROM pg_policies
           WHERE schemaname = 'public' AND tablename = 'calculation_run' AND policyname LIKE 'org\_node\_%' LOOP
   EXECUTE format('CREATE POLICY %I ON public.%I AS RESTRICTIVE FOR %s TO %s%s%s',
     p.policyname, t, p.cmd,
     CASE WHEN p.roles = ARRAY['kn_org_root']::name[] THEN 'kn_org_root' ELSE 'SESSION_USER' END,
     CASE WHEN p.qual IS NULL THEN '' ELSE ' USING (' || replace(p.qual, 'calculation_run.', '') || ')' END,
     CASE WHEN p.with_check IS NULL THEN '' ELSE ' WITH CHECK (' || replace(p.with_check, 'calculation_run.', '') || ')' END);
  END LOOP;
 END LOOP;
END $tables$;
