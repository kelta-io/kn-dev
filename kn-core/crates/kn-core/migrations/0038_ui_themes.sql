-- Kelta Next core schema 0038 (spec p2/23): `ui_theme` is the `ui-themes` collection, a tenant's
-- colors, logo and density per mode. `tokens` holds complete light and dark maps; its schema and
-- the contrast pairs are checked by the `ui-themes` hook, never by a CHECK, so the server keeps no
-- copy of the catalog's tokens.
CREATE TABLE ui_theme (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100),
    display_name text NOT NULL,
    description text,
    tokens jsonb NOT NULL,
    logo jsonb,
    density text NOT NULL DEFAULT 'compact',
    default_mode text NOT NULL DEFAULT 'system',
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);
ALTER TABLE ui_theme ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY ui_theme FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON ui_theme FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
