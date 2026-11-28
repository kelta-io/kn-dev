-- Kelta Next core schema 0115 (kn-dev spec p2/42 C1): `ui_hierarchy` is the `ui-hierarchies`
-- config type, a tenant's trees. `levels` holds the level list; its schema (kn-protocol
-- ui-hierarchy-levels.v1) and the order of its parent keys are checked by the pipeline, never by a
-- CHECK.
CREATE TABLE ui_hierarchy (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100),
    display_name text NOT NULL,
    description text,
    levels jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);
ALTER TABLE ui_hierarchy ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY ui_hierarchy FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON ui_hierarchy FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
