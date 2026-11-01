-- The shell's routes and setup hub categories (spec p1/11 → ui-routes and ui-setup-categories):
-- two tenant tables of core's package, kind config, read-only in Phase 1. The package loader
-- seeds every tenant's rows (records/ui-routes.json, records/ui-setup-categories.json); the shell
-- reads them through the generic record API.

CREATE TABLE ui_route (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100),
    path text NOT NULL CHECK (char_length(path) BETWEEN 1 AND 200),
    area text NOT NULL CHECK (area IN ('setup', 'app')),
    chrome text NOT NULL CHECK (chrome IN ('setup', 'app', 'none')),
    target jsonb NOT NULL CHECK (jsonb_typeof(target) = 'object'),
    title text,
    description text,
    icon text,
    permissions jsonb,
    setup_category text,
    enabled boolean,
    sort_order integer,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);

CREATE TABLE ui_setup_category (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100),
    display_name text NOT NULL,
    description text,
    icon text,
    "group" text NOT NULL,
    sort_order integer,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);

DO $$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['ui_route', 'ui_setup_category'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', t);
        EXECUTE format('CREATE POLICY tenant_isolation ON %I FOR ALL '
                       'USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()), '
                       'NULLIF(current_setting(''app.current_tenant_id'', true), '''')::uuid)) '
                       'WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()), '
                       'NULLIF(current_setting(''app.current_tenant_id'', true), '''')::uuid))', t);
    END LOOP;
END
$$;
