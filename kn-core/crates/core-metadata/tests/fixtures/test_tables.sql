-- The tables of core-metadata's test collections (src/testing.rs), with spec p1/02's conventions.
CREATE TABLE tool (id uuid PRIMARY KEY, tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL, code text, serial text, secret text, stamp text, size integer,
    created_at timestamptz NOT NULL DEFAULT now(), created_by uuid, updated_at timestamptz NOT NULL,
    updated_by uuid, UNIQUE (tenant_id, id));
CREATE TABLE gadget (id uuid PRIMARY KEY, tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text, created_at timestamptz NOT NULL DEFAULT now(), created_by uuid,
    updated_at timestamptz NOT NULL, updated_by uuid, UNIQUE (tenant_id, id));
CREATE TABLE entry (id uuid PRIMARY KEY, tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text, created_at timestamptz NOT NULL DEFAULT now(), created_by uuid,
    updated_at timestamptz NOT NULL, updated_by uuid, UNIQUE (tenant_id, id));
DO $$
DECLARE t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['tool', 'gadget', 'entry'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', t);
        EXECUTE format('CREATE POLICY tenant_isolation ON %I FOR ALL '
            'USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()), '
            'NULLIF(current_setting(''app.current_tenant_id'', true), '''')::uuid)) '
            'WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()), '
            'NULLIF(current_setting(''app.current_tenant_id'', true), '''')::uuid))', t);
    END LOOP;
END $$;
-- A platform table for the platform-resource tests: RLS forced, no policy.
CREATE TABLE test_tier (id uuid PRIMARY KEY, code text NOT NULL UNIQUE, label text, rank integer,
    created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL);
ALTER TABLE test_tier ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY test_tier FORCE ROW LEVEL SECURITY;
