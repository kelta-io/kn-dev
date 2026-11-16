-- Kelta Next core schema 0066 (kn-dev spec p4/01 C9, C15, C19): module versions.
--
-- Platform tables (RLS enabled and forced, no policy: only a `PlatformTx` reads them, rule 4):
-- `module_version` is the platform registry, one row per (module id, version): the distribution's
-- seeded modules (`origin` `distribution`, no URL) and the operator's registrations (`registered`,
-- by URL). `module_version_file` lists each version's files in fetch order (C9), and
-- `module_blob` holds their bytes, content-addressed by SHA-256. A blob is kept while a file row
-- references it (`ON DELETE RESTRICT`); deleting a version deletes the blobs no other version
-- references, in the same transaction (core-modules `PgBlobs`).
--
-- Tenant tables (the forced `tenant_isolation` policy): `tenant_module_version`,
-- `tenant_module_version_file` and `tenant_module_blob` are a tenant's own versions, fetched by
-- its admin (`tier` `tenant` only, C7). A tenant's blob belongs to that tenant alone: no blob is
-- shared across tenants or with the platform. `module_fetch_budget` is the tenant's fetch window
-- (`modules.fetch.max-per-minute`); its row also serializes the tenant's version writers, so the
-- quota and the stored bytes stay bounded.

CREATE TABLE module_blob (
    sha256 text PRIMARY KEY CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    content bytea NOT NULL,
    bytes bigint NOT NULL CHECK (bytes >= 0),
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE module_version (
    id uuid PRIMARY KEY,
    module_id text NOT NULL CHECK (module_id ~ '^[a-z][a-z0-9-]{1,62}$'),
    version text NOT NULL CHECK (char_length(version) BETWEEN 1 AND 64),
    tier text NOT NULL CHECK (tier IN ('system', 'platform', 'tenant')),
    origin text NOT NULL CHECK (origin IN ('distribution', 'registered')),
    url text CHECK (char_length(url) BETWEEN 1 AND 2048),
    base_url text CHECK (char_length(base_url) BETWEEN 1 AND 2048),
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 120),
    description text CHECK (char_length(description) <= 1000),
    author text,
    manifest jsonb NOT NULL CHECK (jsonb_typeof(manifest) = 'object'),
    manifest_sha256 text NOT NULL CHECK (manifest_sha256 ~ '^[0-9a-f]{64}$'),
    package_sha256 text NOT NULL CHECK (package_sha256 ~ '^[0-9a-f]{64}$'),
    ui_sha256 text CHECK (ui_sha256 ~ '^[0-9a-f]{64}$'),
    bytes bigint NOT NULL CHECK (bytes >= 0),
    withdrawn boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (module_id, version),
    CHECK ((origin = 'distribution') = (url IS NULL))
);

CREATE TABLE module_version_file (
    version_id uuid NOT NULL REFERENCES module_version (id) ON DELETE CASCADE,
    ordinal integer NOT NULL CHECK (ordinal >= 0),
    kind text NOT NULL CHECK (kind IN ('manifest', 'package', 'ui-manifest', 'ui-asset', 'wasm')),
    path text NOT NULL CHECK (char_length(path) BETWEEN 1 AND 4096),
    sha256 text NOT NULL REFERENCES module_blob (sha256) ON DELETE RESTRICT,
    bytes bigint NOT NULL CHECK (bytes >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (version_id, ordinal)
);
CREATE INDEX module_version_file_blob ON module_version_file (sha256);

CREATE TABLE tenant_module_blob (
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    sha256 text NOT NULL CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    content bytea NOT NULL,
    bytes bigint NOT NULL CHECK (bytes >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, sha256)
);

CREATE TABLE tenant_module_version (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    module_id text NOT NULL CHECK (module_id ~ '^[a-z][a-z0-9-]{1,62}$'),
    version text NOT NULL CHECK (char_length(version) BETWEEN 1 AND 64),
    tier text NOT NULL CHECK (tier = 'tenant'),
    url text NOT NULL CHECK (char_length(url) BETWEEN 1 AND 2048),
    base_url text CHECK (char_length(base_url) BETWEEN 1 AND 2048),
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 120),
    description text CHECK (char_length(description) <= 1000),
    author text,
    manifest jsonb NOT NULL CHECK (jsonb_typeof(manifest) = 'object'),
    manifest_sha256 text NOT NULL CHECK (manifest_sha256 ~ '^[0-9a-f]{64}$'),
    package_sha256 text NOT NULL CHECK (package_sha256 ~ '^[0-9a-f]{64}$'),
    ui_sha256 text CHECK (ui_sha256 ~ '^[0-9a-f]{64}$'),
    bytes bigint NOT NULL CHECK (bytes >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, module_id, version)
);

CREATE TABLE tenant_module_version_file (
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    version_id uuid NOT NULL,
    ordinal integer NOT NULL CHECK (ordinal >= 0),
    kind text NOT NULL CHECK (kind IN ('manifest', 'package', 'ui-manifest', 'ui-asset', 'wasm')),
    path text NOT NULL CHECK (char_length(path) BETWEEN 1 AND 4096),
    sha256 text NOT NULL,
    bytes bigint NOT NULL CHECK (bytes >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, version_id, ordinal),
    FOREIGN KEY (tenant_id, version_id) REFERENCES tenant_module_version (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, sha256) REFERENCES tenant_module_blob (tenant_id, sha256) ON DELETE RESTRICT
);
CREATE INDEX tenant_module_version_file_blob ON tenant_module_version_file (tenant_id, sha256);

CREATE TABLE module_fetch_budget (
    tenant_id uuid PRIMARY KEY REFERENCES tenant (id) ON DELETE RESTRICT,
    window_started_at timestamptz NOT NULL,
    count integer NOT NULL CHECK (count >= 0),
    created_at timestamptz NOT NULL DEFAULT now()
);

DO $$
DECLARE
    name text;
BEGIN
    FOREACH name IN ARRAY ARRAY['tenant_module_blob', 'tenant_module_version', 'tenant_module_version_file',
                                'module_fetch_budget'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', name);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', name);
        EXECUTE format($p$CREATE POLICY tenant_isolation ON %I FOR ALL
            USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
            WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))$p$, name);
    END LOOP;
    FOREACH name IN ARRAY ARRAY['module_blob', 'module_version', 'module_version_file'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', name);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', name);
    END LOOP;
END $$;
