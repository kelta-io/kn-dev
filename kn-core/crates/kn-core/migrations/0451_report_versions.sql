-- Kn-dev spec p11/04 B: the versions of a saved report. Each save that changes what a report says
-- keeps one (R6); only its owner reads them, or whoever writes the workspace's reports (R7).
CREATE TABLE report_version (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    report_id uuid NOT NULL,
    -- The report's owner, copied: a binding below the root writes owned rows only, as for `report`.
    owner_id uuid,
    number integer NOT NULL CHECK (number > 0),
    title text NOT NULL,
    description text,
    definition jsonb NOT NULL,
    -- Who saved it (`created_at` says when); nobody for a package. A person who left keeps the row without a name.
    saved_by uuid,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, report_id, number),
    FOREIGN KEY (tenant_id, report_id) REFERENCES report (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, owner_id) REFERENCES platform_user (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, saved_by) REFERENCES platform_user (tenant_id, id) ON DELETE SET NULL (saved_by)
);

ALTER TABLE report_version ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY report_version FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON report_version FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
CREATE POLICY org_root_write_insert ON report_version AS RESTRICTIVE FOR INSERT TO SESSION_USER
    WITH CHECK (owner_id IS NOT NULL);
CREATE POLICY org_root_write_update ON report_version AS RESTRICTIVE FOR UPDATE TO SESSION_USER
    USING (owner_id IS NOT NULL) WITH CHECK (owner_id IS NOT NULL);
CREATE POLICY org_root_write_delete ON report_version AS RESTRICTIVE FOR DELETE TO SESSION_USER
    USING (owner_id IS NOT NULL);

-- Every report saved before this has one version: what it says now.
INSERT INTO report_version (id, tenant_id, report_id, owner_id, number, title, description, definition, saved_by, created_at)
SELECT gen_random_uuid(), r.tenant_id, r.id, r.owner_id, 1, r.display_name, r.description, r.definition, u.id, r.updated_at
FROM report r LEFT JOIN platform_user u ON u.tenant_id = r.tenant_id AND u.id = COALESCE(r.updated_by, r.created_by);
