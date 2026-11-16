-- Settings (spec p1/04 → Storage): the tier list, definitions, platform-level values and tenant
-- values. `tier`, `setting_definition` and `setting_platform_value` are platform tables (RLS on,
-- no policy: only a PlatformTx reads them); `setting_value` is a tenant table. Phase 1 stores
-- tenant values only (Q29): profile and user values add `profile_id` / `user_id` with their
-- composite foreign keys (Q26) when the first setting needs them.

-- Platform table (Q28): the tier list is data, platform content of core's package.
CREATE TABLE tier (
    id uuid PRIMARY KEY,
    code text NOT NULL UNIQUE CHECK (code ~ '^[A-Z][A-Z0-9_]{0,63}$'),
    label text NOT NULL CHECK (char_length(label) BETWEEN 1 AND 200),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL
);

-- Platform table: definitions, platform content of the packages (owner `core` or `module:<id>`).
CREATE TABLE setting_definition (
    id uuid PRIMARY KEY,
    key text NOT NULL UNIQUE CHECK (char_length(key) <= 128),
    label text NOT NULL CHECK (char_length(label) BETWEEN 1 AND 200),
    description text NOT NULL DEFAULT '' CHECK (char_length(description) <= 2000),
    category text NOT NULL CHECK (char_length(category) BETWEEN 1 AND 100),
    schema jsonb NOT NULL,
    default_value jsonb NOT NULL,
    allowed_scopes jsonb NOT NULL CHECK (jsonb_typeof(allowed_scopes) = 'array'
                                         AND jsonb_array_length(allowed_scopes) > 0),
    exposure text NOT NULL CHECK (exposure IN ('client', 'admin', 'platform')),
    write_permission text NOT NULL DEFAULT 'CUSTOMIZE_APPLICATION' CHECK (char_length(write_permission) <= 100),
    user_editable boolean NOT NULL DEFAULT false,
    protected boolean NOT NULL DEFAULT false,
    secret boolean NOT NULL DEFAULT false CHECK (NOT secret),
    restart_required boolean NOT NULL DEFAULT false CHECK (NOT restart_required),
    owner text NOT NULL CHECK (owner = 'core' OR owner ~ '^module:[a-z][a-z0-9-]*$'),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL
);

-- Platform table: platform values and tier values, written only by the settings write path.
CREATE TABLE setting_platform_value (
    id uuid PRIMARY KEY,
    scope text NOT NULL CHECK (scope IN ('platform', 'tier')),
    tier_id uuid REFERENCES tier (id),
    key text NOT NULL CHECK (char_length(key) <= 128),
    value jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    CHECK ((scope = 'tier') = (tier_id IS NOT NULL)),
    UNIQUE NULLS NOT DISTINCT (scope, tier_id, key)
);

-- Tenant table: tenant values (`setting-values`, kind config).
CREATE TABLE setting_value (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    scope text NOT NULL CHECK (scope IN ('tenant')),
    key text NOT NULL CHECK (char_length(key) <= 128),
    value jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, scope, key),
    UNIQUE (tenant_id, id)
);

DO $$
DECLARE
    t text;
BEGIN
    EXECUTE 'ALTER TABLE setting_value ENABLE ROW LEVEL SECURITY';
    EXECUTE 'ALTER TABLE ONLY setting_value FORCE ROW LEVEL SECURITY';
    EXECUTE 'CREATE POLICY tenant_isolation ON setting_value FOR ALL '
            'USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()), '
            'NULLIF(current_setting(''app.current_tenant_id'', true), '''')::uuid)) '
            'WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()), '
            'NULLIF(current_setting(''app.current_tenant_id'', true), '''')::uuid))';
    FOREACH t IN ARRAY ARRAY['tier', 'setting_definition', 'setting_platform_value'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', t);
    END LOOP;
END
$$;
