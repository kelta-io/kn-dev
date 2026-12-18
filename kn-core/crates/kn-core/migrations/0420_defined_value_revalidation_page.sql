-- A queued page fixes its scan boundary before any of its records commit.
ALTER TABLE defined_value_revalidation_job
    ADD COLUMN page_job_id uuid,
    ADD COLUMN page_next text,
    ADD COLUMN page_prepared boolean NOT NULL DEFAULT false;

-- Internal receipts. The run coordinator and its record transactions can be at different
-- nodes, so this table is tenant-scoped. Record and failure writes still use node RLS.
CREATE TABLE defined_value_revalidation_page_record (
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    job_id uuid NOT NULL,
    record_id uuid NOT NULL,
    org_node_id uuid NOT NULL,
    outcome jsonb,
    PRIMARY KEY (tenant_id, job_id, record_id)
);

ALTER TABLE defined_value_revalidation_page_record ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY defined_value_revalidation_page_record FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON defined_value_revalidation_page_record
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
