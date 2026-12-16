-- Kelta Next core schema 0380 (kn-dev spec p10/11 R39): the log of a re-validation run's failures
-- and the `REVALIDATION` change source.
--
-- `defined_value_revalidation_result` is the `defined-value-revalidation-results` log collection:
-- one row per record a real run could not move to the set it resolves now. The run writes the rows
-- in its own transaction; the API only reads them.

CREATE TABLE defined_value_revalidation_result (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    org_node_id uuid NOT NULL,
    run text NOT NULL CHECK (char_length(run) BETWEEN 1 AND 100),
    record_collection text NOT NULL CHECK (char_length(record_collection) BETWEEN 1 AND 100),
    record_id text NOT NULL,
    field text NOT NULL CHECK (char_length(field) BETWEEN 1 AND 100),
    from_set_id text,
    to_set_id text,
    errors jsonb,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, org_node_id) REFERENCES org_node (tenant_id, id)
);
CREATE INDEX defined_value_revalidation_result_created ON defined_value_revalidation_result (tenant_id, created_at DESC, id DESC);
CREATE INDEX defined_value_revalidation_result_run ON defined_value_revalidation_result (tenant_id, run);
CREATE INDEX no_defined_value_revalidation_result ON defined_value_revalidation_result (tenant_id, org_node_id, created_at, id);

-- The tenant policy and the node policy set, copied as 0330 does.
DO $tables$
DECLARE
 t text;
 p record;
BEGIN
 FOREACH t IN ARRAY ARRAY['defined_value_revalidation_result'] LOOP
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

-- R39: a re-validation's re-pin is `REVALIDATION` in history.
ALTER TABLE data_record_version DROP CONSTRAINT data_record_version_change_source_check;
ALTER TABLE data_record_version ADD CONSTRAINT data_record_version_change_source_check
    CHECK (change_source IN ('API', 'WORKFLOW', 'SYSTEM', 'IMPORT', 'APPROVAL', 'BULK', 'CALCULATION', 'ERASURE', 'REVALIDATION'));
