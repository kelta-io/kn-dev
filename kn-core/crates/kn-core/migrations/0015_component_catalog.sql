-- The read-only component vocabulary (spec p2/09). Descriptors are package content, installed
-- per tenant by the loader; this migration creates storage only.
CREATE TABLE component (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    key text NOT NULL,
    display_name text NOT NULL,
    description text,
    category text NOT NULL,
    icon text,
    version text NOT NULL,
    placements jsonb NOT NULL CHECK (jsonb_typeof(placements) = 'array'),
    code_export jsonb,
    props_schema jsonb NOT NULL CHECK (jsonb_typeof(props_schema) = 'object'),
    events jsonb NOT NULL CHECK (jsonb_typeof(events) = 'array'),
    slots jsonb NOT NULL CHECK (jsonb_typeof(slots) = 'array'),
    test_ids jsonb NOT NULL CHECK (jsonb_typeof(test_ids) = 'object'),
    a11y jsonb NOT NULL CHECK (jsonb_typeof(a11y) = 'object'),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, key)
);
ALTER TABLE component ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY component FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON component FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
        NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
        NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
