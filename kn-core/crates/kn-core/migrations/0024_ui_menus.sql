-- Kelta Next core schema 0024 (spec p2/22): `ui_menu` is the `ui-menus` collection. A row with an
-- owner is one user's personal menu (p2/22 → Personal rows). The partial indexes back what the
-- `ui-menus` hooks check first: one personal menu per user, one shared row per closed region.
CREATE TABLE ui_menu (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100),
    display_name text NOT NULL,
    description text,
    icon text,
    -- No CHECK: the chrome trusts no row, so a value changed by SQL reaches its last resort.
    region text,
    items jsonb NOT NULL DEFAULT '[]',
    enabled boolean NOT NULL DEFAULT true,
    sort_order integer NOT NULL DEFAULT 0,
    owner_id uuid,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE NULLS NOT DISTINCT (tenant_id, owner_id, name),
    FOREIGN KEY (tenant_id, owner_id) REFERENCES platform_user (tenant_id, id) ON DELETE CASCADE
);
CREATE UNIQUE INDEX ui_menu_one_personal ON ui_menu (tenant_id, owner_id) WHERE owner_id IS NOT NULL;
CREATE UNIQUE INDEX ui_menu_one_region ON ui_menu (tenant_id, region)
    WHERE owner_id IS NULL AND region IN ('setup', 'user');
ALTER TABLE ui_menu ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY ui_menu FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON ui_menu FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
