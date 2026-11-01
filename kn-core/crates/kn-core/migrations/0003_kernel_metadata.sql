-- Kelta Next core schema 0003 (spec p1/03): the kernel metamodel's tables, metadata history and
-- package provenance. Spec p1/02's conventions throughout: uuid ids from the application, every
-- tenant table with tenant_id → tenant ON DELETE RESTRICT, UNIQUE (tenant_id, id) (spec p1/07
-- review 2026-11-01) and the one tenant_isolation policy; children reference their parent by
-- (tenant_id, …); platform tables with RLS forced and no policy; text, timestamptz, jsonb; a value
-- list is a CHECK only where code branches on the value (spec p1/03 Q24).
--
-- A kernel field's column is the snake_case of its name, with the column type of its field
-- type's storage type (`migrate` checks both, package check 8). A LOOKUP is ON DELETE SET NULL
-- (<column>), a MASTER_DETAIL ON DELETE CASCADE. The audit references created_by and updated_by
-- carry no foreign key (users are anonymized, never deleted; a platform write stamps NULL).
-- Validator rules (lengths, required with a default) are the pipeline's, not CHECKs.
--
-- Nothing is seeded: `migrate`'s step load-core-metadata-package installs the core package into
-- every tenant.

-- `tenants`: the kept kernel fields 0001 lacks (spec p1/03 Q17, C31). `edition` has no value
-- list and no default (C32): slice p1/04 checks it against the tier registry.
ALTER TABLE tenant
    ADD COLUMN name text NOT NULL,
    ADD COLUMN edition text NOT NULL,
    ADD COLUMN status text NOT NULL
        CHECK (status IN ('PROVISIONING', 'ACTIVE', 'SUSPENDED', 'DECOMMISSIONED')),
    ADD COLUMN parent_tenant_id uuid REFERENCES tenant (id) ON DELETE SET NULL,
    ADD COLUMN created_by uuid,
    ADD COLUMN updated_by uuid;

-- `profiles`.
CREATE TABLE profile (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL,
    description text,
    is_system boolean,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id)
);

-- `users` (kind data, Q6).
CREATE TABLE platform_user (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    email text NOT NULL,
    user_type text NOT NULL CHECK (user_type IN ('INTERNAL', 'PORTAL')),
    username text,
    first_name text,
    last_name text,
    status text NOT NULL
        CHECK (status IN ('ACTIVE', 'INACTIVE', 'LOCKED', 'PENDING_ACTIVATION', 'ANONYMIZED')),
    locale text,
    timezone text,
    profile_id uuid,
    manager_id uuid,
    last_login_at timestamptz,
    login_count integer,
    mfa_enabled boolean,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, profile_id) REFERENCES profile (tenant_id, id) ON DELETE SET NULL (profile_id),
    FOREIGN KEY (tenant_id, manager_id) REFERENCES platform_user (tenant_id, id) ON DELETE SET NULL (manager_id)
);
CREATE INDEX platform_user_profile ON platform_user (tenant_id, profile_id);
CREATE INDEX platform_user_manager ON platform_user (tenant_id, manager_id);

-- `collections`: each tenant's own definition rows (C26).
CREATE TABLE collection (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL,
    display_name text,
    description text,
    path text,
    active boolean,
    system_collection boolean,
    current_version integer NOT NULL,
    display_field_id uuid,
    adapter_config jsonb,
    track_history boolean,
    capture_geo boolean,
    owner_field text,
    owner_scope text,
    owner_scope_reads boolean,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);

-- `fields`: children of `collection`. `immutable` and `column_name` serve slice p1/07 (spec p1/07
-- Q6).
CREATE TABLE field (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    collection_id uuid NOT NULL,
    name text NOT NULL,
    display_name text,
    type text NOT NULL,
    required boolean,
    unique_constraint boolean,
    indexed boolean,
    default_value jsonb,
    reference_target text,
    field_order integer,
    active boolean,
    constraints jsonb,
    description text,
    field_type_config jsonb,
    auto_number_sequence_name text,
    relationship_type text,
    relationship_name text,
    cascade_delete boolean,
    reference_collection_id uuid,
    track_history boolean,
    system_maintained boolean,
    searchable boolean,
    immutable boolean,
    column_name text,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, collection_id, name),
    FOREIGN KEY (tenant_id, collection_id) REFERENCES collection (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, reference_collection_id) REFERENCES collection (tenant_id, id)
        ON DELETE SET NULL (reference_collection_id)
);
CREATE INDEX field_reference_collection ON field (tenant_id, reference_collection_id);

ALTER TABLE collection
    ADD FOREIGN KEY (tenant_id, display_field_id) REFERENCES field (tenant_id, id)
        ON DELETE SET NULL (display_field_id);
CREATE INDEX collection_display_field ON collection (tenant_id, display_field_id);

-- `field-types`: the catalog, per tenant (Q18).
CREATE TABLE field_type (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    key text NOT NULL,
    display_name text NOT NULL,
    description text,
    storage_type text NOT NULL,
    storage_config jsonb,
    validation jsonb,
    aliases jsonb,
    relationship text,
    renderer text,
    formatter text,
    masking jsonb,
    search text,
    active boolean,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, key)
);

-- Metadata history (spec p1/03 → History contract). Rows are written once. record_id has no
-- foreign key, so history outlives the record; versions of one record are serialized by the
-- record's own row lock, with the unique key as a backstop (Q23).
CREATE TABLE record_version (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    collection_id uuid NOT NULL,
    record_id uuid NOT NULL,
    version_number integer NOT NULL CHECK (version_number > 0),
    change_type text NOT NULL CHECK (change_type IN ('CREATED', 'UPDATED', 'DELETED')),
    change_source text NOT NULL CHECK (change_source IN ('API', 'WORKFLOW', 'SYSTEM', 'IMPORT')),
    changed_by uuid,
    changed_fields jsonb NOT NULL,
    snapshot jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, collection_id, record_id, version_number),
    FOREIGN KEY (tenant_id, collection_id) REFERENCES collection (tenant_id, id) ON DELETE RESTRICT
);

-- Provenance of package records (Q8): one row per package-applied record.
CREATE TABLE package_resource (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    package_key text NOT NULL,
    resource_type text NOT NULL,
    natural_key text NOT NULL,
    resource_id uuid NOT NULL,
    ownership text NOT NULL CHECK (ownership IN ('CREATED', 'ADOPTED')),
    content_hash text,
    package_version text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, package_key, resource_type, natural_key)
);

-- One row per tenant and installed package (Q20).
CREATE TABLE package_install (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    package_key text NOT NULL,
    version text NOT NULL,
    package_hash text NOT NULL,
    installed_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, package_key)
);

-- Platform table: the package hash the last fully successful `migrate` installed into every
-- tenant (serve readiness, C2).
CREATE TABLE package_state (
    id uuid PRIMARY KEY,
    package_key text NOT NULL UNIQUE,
    version text NOT NULL,
    package_hash text NOT NULL,
    installed_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL
);

-- Platform table: provenance of platform content (C33).
CREATE TABLE package_platform_resource (
    id uuid PRIMARY KEY,
    package_key text NOT NULL,
    resource_type text NOT NULL,
    natural_key text NOT NULL,
    resource_id uuid NOT NULL,
    content_hash text NOT NULL,
    package_version text NOT NULL,
    state text NOT NULL CHECK (state IN ('CURRENT', 'ORPHANED')),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL,
    UNIQUE (package_key, resource_type, natural_key)
);

-- RLS: forced everywhere; the tenant tables get the one policy form, the platform tables none.
DO $$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['profile', 'platform_user', 'collection', 'field', 'field_type',
                             'record_version', 'package_resource', 'package_install'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', t);
        EXECUTE format(
            'CREATE POLICY tenant_isolation ON %I FOR ALL '
            'USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()), '
            'NULLIF(current_setting(''app.current_tenant_id'', true), '''')::uuid)) '
            'WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()), '
            'NULLIF(current_setting(''app.current_tenant_id'', true), '''')::uuid))', t);
    END LOOP;
    FOREACH t IN ARRAY ARRAY['package_state', 'package_platform_resource'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', t);
    END LOOP;
END
$$;
