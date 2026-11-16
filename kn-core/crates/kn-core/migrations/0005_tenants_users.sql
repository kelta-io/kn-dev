-- Tenants, users and the platform-admin grant (spec p1/06 → Tables and migration; spec p1/09b
-- X17). Conventions of spec p1/02: tenant tables with tenant_id → tenant ON DELETE RESTRICT,
-- UNIQUE (tenant_id, id) and the one tenant_isolation policy; children reference their parent by
-- (tenant_id, …); platform tables with RLS forced and no policy. Contract: docs/schema.md.

-- `tenants`: the kernel slug rule (R2) as a CHECK, so no write path can store another slug.
ALTER TABLE tenant
    ADD CONSTRAINT tenant_slug_format CHECK (slug ~ '^[a-z][a-z0-9-]{1,61}[a-z0-9]$'),
    -- When status last changed, on the database's clock (spec p1/09b X17): kn-identity compares
    -- it with its own created_at columns.
    ADD COLUMN status_changed_at timestamptz NOT NULL DEFAULT now();

-- The tenant's data schema is derived from its id (C7, spec p1/02 Q10): `t_` and the id's 32 hex
-- digits. Provisioning leaves the column out and this fills it; slice p1/07 creates the schema on
-- first use. A value written explicitly is kept (fixtures, the Phase 7 converter).
CREATE FUNCTION kn_tenant_data_schema() RETURNS trigger
    LANGUAGE plpgsql
    SET search_path = pg_catalog, public
AS $$
BEGIN
    IF NEW.data_schema IS NULL THEN
        NEW.data_schema := 't_' || replace(NEW.id::text, '-', '');
    END IF;
    RETURN NEW;
END
$$;
CREATE TRIGGER tenant_data_schema BEFORE INSERT ON tenant
    FOR EACH ROW EXECUTE FUNCTION kn_tenant_data_schema();

-- `status_changed_at` follows every status change, whatever the write path (X17).
CREATE FUNCTION kn_status_changed_at() RETURNS trigger
    LANGUAGE plpgsql
    SET search_path = pg_catalog, public
AS $$
BEGIN
    IF NEW.status IS DISTINCT FROM OLD.status THEN
        NEW.status_changed_at := now();
    END IF;
    RETURN NEW;
END
$$;
CREATE TRIGGER tenant_status_changed_at BEFORE UPDATE OF status ON tenant
    FOR EACH ROW EXECUTE FUNCTION kn_status_changed_at();

-- `users`: one user per email in a tenant, stored lower-cased (R12, R13, C13); usernames unique
-- ignoring case (C14); the sign-in lookup and the status filter are indexed.
ALTER TABLE platform_user
    ADD CONSTRAINT platform_user_email_unique UNIQUE (tenant_id, email),
    ADD CONSTRAINT platform_user_email_lower CHECK (email = lower(email)),
    ADD COLUMN status_changed_at timestamptz NOT NULL DEFAULT now();
CREATE UNIQUE INDEX platform_user_username_unique ON platform_user (tenant_id, lower(username))
    WHERE username IS NOT NULL;
CREATE INDEX platform_user_status ON platform_user (tenant_id, status);
CREATE TRIGGER platform_user_status_changed_at BEFORE UPDATE OF status ON platform_user
    FOR EACH ROW EXECUTE FUNCTION kn_status_changed_at();

-- `profile-system-permissions` (X1): each profile's system permissions, granted or not. Core
-- package content, read-only in Phase 1.
CREATE TABLE profile_system_permission (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    profile_id uuid NOT NULL,
    permission_name text NOT NULL CHECK (char_length(permission_name) BETWEEN 1 AND 100),
    granted boolean NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, profile_id, permission_name),
    FOREIGN KEY (tenant_id, profile_id) REFERENCES profile (tenant_id, id) ON DELETE CASCADE
);

-- Platform table (C10): the platform-admin grant. A revoke keeps the row (C26); at most one grant
-- in effect per user. Its columns are not named tenant_id: a platform table has none (spec p1/02
-- convention 4). created_by and revoked_by are audit values with no foreign key (spec p1/03).
CREATE TABLE platform_admin (
    id uuid PRIMARY KEY,
    grantee_tenant_id uuid NOT NULL,
    grantee_user_id uuid NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    revoked_at timestamptz,
    revoked_by uuid,
    CHECK (revoked_by IS NULL OR revoked_at IS NOT NULL),
    FOREIGN KEY (grantee_tenant_id, grantee_user_id) REFERENCES platform_user (tenant_id, id) ON DELETE RESTRICT
);
CREATE UNIQUE INDEX platform_admin_in_effect ON platform_admin (grantee_tenant_id, grantee_user_id)
    WHERE revoked_at IS NULL;

DO $$
BEGIN
    EXECUTE 'ALTER TABLE profile_system_permission ENABLE ROW LEVEL SECURITY';
    EXECUTE 'ALTER TABLE ONLY profile_system_permission FORCE ROW LEVEL SECURITY';
    EXECUTE 'CREATE POLICY tenant_isolation ON profile_system_permission FOR ALL '
            'USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()), '
            'NULLIF(current_setting(''app.current_tenant_id'', true), '''')::uuid)) '
            'WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()), '
            'NULLIF(current_setting(''app.current_tenant_id'', true), '''')::uuid))';
    EXECUTE 'ALTER TABLE platform_admin ENABLE ROW LEVEL SECURITY';
    EXECUTE 'ALTER TABLE ONLY platform_admin FORCE ROW LEVEL SECURITY';
END
$$;
