-- Kelta Next core schema 0070 (kn-dev spec p4/03 C1, C3, C22): a tenant's module installs.
--
-- `tenant_module` is one install per (tenant, module id) (R4): the version it runs (exactly one
-- of the tenant's own `tenant_module_version` or the registry's `module_version`, each `ON
-- DELETE RESTRICT`, so a version in use cannot be deleted, C26), its service principal (spec
-- p4/02 C16, `NOT NULL` and unique), the principal's current grants, the module's lifecycle
-- state and `status`, C21's one expression as a stored generated column. The name, tier, source,
-- origin, URL and base URL are the installed version's, kept here so the generic record routes
-- serve them (C1). `module_version_ref` and `module_version_type` serve the polymorphic
-- `moduleVersion` relationship (one JSON:API type, `module-versions`, for both stores).
--
-- `tenant_module_apply` is the consent record (C3): one row per committed apply, never updated,
-- never purged. It keeps the version's digests, so the record stands after the version or the
-- install is gone; `tenant_module_id` and `module_version_id` have no foreign key.
--
-- `tenant_module_notice` holds the lifecycle notices not yet settled (C22). It has no foreign key
-- to the install, so an `uninstalled` notice outlives it. A settle deletes the row.
--
-- All three are tenant tables under the forced `tenant_isolation` policy (rule 4).

CREATE TABLE tenant_module (
    id uuid NOT NULL,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    module_id text NOT NULL CHECK (module_id ~ '^[a-z][a-z0-9-]{1,62}$'),
    tenant_module_version_id uuid,
    module_version_id uuid REFERENCES module_version (id) ON DELETE RESTRICT,
    module_version_ref uuid GENERATED ALWAYS AS (COALESCE(tenant_module_version_id, module_version_id)) STORED,
    module_version_type text GENERATED ALWAYS AS ('module-versions'::text) STORED,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 120),
    version text NOT NULL CHECK (char_length(version) BETWEEN 1 AND 64),
    tier text NOT NULL CHECK (tier = 'tenant'),
    source text NOT NULL CHECK (source IN ('tenant', 'platform')),
    origin text NOT NULL CHECK (origin IN ('distribution', 'registered', 'fetched')),
    url text CHECK (char_length(url) BETWEEN 1 AND 2048),
    base_url text CHECK (char_length(base_url) BETWEEN 1 AND 2048),
    enabled boolean NOT NULL DEFAULT true,
    principal_id uuid NOT NULL,
    grants jsonb NOT NULL CHECK (jsonb_typeof(grants) = 'object'),
    acknowledged_version text,
    last_error jsonb CHECK (last_error IS NULL OR jsonb_typeof(last_error) = 'object'),
    notice_sequence integer NOT NULL DEFAULT 0 CHECK (notice_sequence >= 0),
    delivered_sequence integer NOT NULL DEFAULT 0 CHECK (delivered_sequence >= 0),
    installed_at timestamptz NOT NULL DEFAULT now(),
    installed_by uuid,
    upgraded_at timestamptz,
    last_apply_id uuid,
    status text NOT NULL GENERATED ALWAYS AS (
        CASE
            WHEN NOT enabled THEN 'disabled'
            WHEN last_error IS NOT NULL THEN 'failed'
            WHEN base_url IS NULL OR acknowledged_version IS NOT NULL THEN 'active'
            ELSE 'pending'
        END
    ) STORED,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, module_id),
    UNIQUE (principal_id),
    FOREIGN KEY (tenant_id, principal_id) REFERENCES platform_user (tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, tenant_module_version_id) REFERENCES tenant_module_version (tenant_id, id)
        ON DELETE RESTRICT,
    CONSTRAINT tenant_module_one_version CHECK ((tenant_module_version_id IS NULL) <> (module_version_id IS NULL)),
    CHECK ((tenant_module_version_id IS NULL) = (source = 'platform'))
);
CREATE INDEX tenant_module_tenant_version ON tenant_module (tenant_id, tenant_module_version_id);
CREATE INDEX tenant_module_registry_version ON tenant_module (module_version_id);

CREATE TABLE tenant_module_apply (
    id uuid NOT NULL,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    operation text NOT NULL CHECK (operation IN ('install', 'upgrade', 'uninstall')),
    module_id text NOT NULL,
    tenant_module_id uuid NOT NULL,
    module_version_id uuid NOT NULL,
    module_version_type text GENERATED ALWAYS AS ('module-versions'::text) STORED,
    from_version text,
    to_version text,
    manifest_sha256 text NOT NULL CHECK (manifest_sha256 ~ '^[0-9a-f]{64}$'),
    package_sha256 text NOT NULL CHECK (package_sha256 ~ '^[0-9a-f]{64}$'),
    plan_digest text NOT NULL CHECK (plan_digest ~ '^[0-9a-f]{64}$'),
    widened jsonb NOT NULL CHECK (jsonb_typeof(widened) = 'array'),
    remove_data boolean NOT NULL DEFAULT false,
    allow_destructive boolean NOT NULL DEFAULT false,
    grants jsonb NOT NULL CHECK (jsonb_typeof(grants) = 'object'),
    egress jsonb NOT NULL CHECK (jsonb_typeof(egress) = 'array'),
    credentials jsonb NOT NULL CHECK (jsonb_typeof(credentials) = 'array'),
    capabilities jsonb NOT NULL CHECK (jsonb_typeof(capabilities) = 'array'),
    counts jsonb NOT NULL CHECK (jsonb_typeof(counts) = 'object'),
    actor_id uuid,
    request_id text,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    PRIMARY KEY (tenant_id, id)
);
CREATE INDEX tenant_module_apply_tenant_created ON tenant_module_apply (tenant_id, created_at DESC, id DESC);

CREATE TABLE tenant_module_notice (
    id uuid NOT NULL,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    tenant_module_id uuid NOT NULL,
    sequence integer NOT NULL CHECK (sequence > 0),
    event text NOT NULL CHECK (event IN ('installed', 'upgraded', 'enabled', 'disabled', 'uninstalled')),
    payload jsonb NOT NULL CHECK (jsonb_typeof(payload) = 'object'),
    state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending', 'superseded')),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, tenant_module_id, sequence)
);

DO $$
DECLARE
    name text;
BEGIN
    FOREACH name IN ARRAY ARRAY['tenant_module', 'tenant_module_apply', 'tenant_module_notice'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', name);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', name);
        EXECUTE format($p$CREATE POLICY tenant_isolation ON %I FOR ALL
            USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
            WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))$p$, name);
    END LOOP;
END $$;
