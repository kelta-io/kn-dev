-- Kelta Next core schema 0435 (P7.01): the private tenant migration journal and stable identity
-- receipts. These are operator infrastructure, not exposed metadata collections. A claim and
-- the PROVISIONING tenant are written in one transaction; the deferred FK permits the claim to
-- reserve the slug before normal provisioning creates the tenant. An existing run is resumable
-- only if its immutable source and target commitments match. Neither table authorizes activation.
CREATE TABLE legacy_migration_run (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED,
    target_slug text NOT NULL CHECK (char_length(target_slug) BETWEEN 3 AND 63),
    source_commit text NOT NULL CHECK (source_commit ~ '^[0-9a-f]{40}$'),
    source_manifest_digest bytea NOT NULL CHECK (octet_length(source_manifest_digest) = 32),
    target_schema_digest bytea NOT NULL CHECK (octet_length(target_schema_digest) = 32),
    plan_digest bytea NOT NULL CHECK (octet_length(plan_digest) = 32),
    stage text NOT NULL CHECK (stage IN ('CLAIMED', 'PROVISIONED', 'MAPPED', 'VERIFIED')),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id),
    UNIQUE (target_slug)
);

CREATE TABLE legacy_migration_identity (
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    run_id uuid NOT NULL,
    source_resource text NOT NULL CHECK (char_length(source_resource) BETWEEN 1 AND 128),
    source_identity_digest bytea NOT NULL CHECK (octet_length(source_identity_digest) = 32),
    target_id uuid NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, run_id, target_id),
    UNIQUE (tenant_id, run_id, source_resource, source_identity_digest),
    FOREIGN KEY (tenant_id, run_id) REFERENCES legacy_migration_run (tenant_id, id) ON DELETE RESTRICT
);

ALTER TABLE legacy_migration_run ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY legacy_migration_run FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON legacy_migration_run
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

ALTER TABLE legacy_migration_identity ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY legacy_migration_identity FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON legacy_migration_identity
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

-- Ordinary node-bound application transactions cannot change a migration journal.
DO $$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['legacy_migration_run', 'legacy_migration_identity'] LOOP
        EXECUTE format('CREATE POLICY org_root_write_insert ON %I AS RESTRICTIVE FOR INSERT TO SESSION_USER WITH CHECK (false)', t);
        EXECUTE format('CREATE POLICY org_root_write_update ON %I AS RESTRICTIVE FOR UPDATE TO SESSION_USER USING (false) WITH CHECK (false)', t);
        EXECUTE format('CREATE POLICY org_root_write_delete ON %I AS RESTRICTIVE FOR DELETE TO SESSION_USER USING (false)', t);
    END LOOP;
END $$;
