-- Picklists (p2/15): field-owned source configuration and shared tenant option lists.
ALTER TABLE field ADD COLUMN picklist jsonb;
CREATE TABLE global_picklist (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant(id) ON DELETE RESTRICT,
    name text NOT NULL,
    display_name text,
    description text,
    "values" jsonb NOT NULL,
    restricted boolean,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);
ALTER TABLE global_picklist ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY global_picklist FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON global_picklist FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
