-- Kelta Next core schema 0001 (spec p1/02): the tenant table, per-tenant database logins
-- (pinned roles) and the policy contract every tenant table follows. `kn-core migrate` runs it
-- as kn_platform, so kn_platform owns every object here. Contract: docs/schema.md.

-- Every table and sequence kn_platform creates from here on is usable by the app role, DML
-- only (C17). The app role is the migrate session's login role: its name comes from
-- session_user, never from a template (R18).
DO $$
BEGIN
    EXECUTE format(
        'ALTER DEFAULT PRIVILEGES FOR ROLE kn_platform GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO %I',
        session_user);
    EXECUTE format(
        'ALTER DEFAULT PRIVILEGES FOR ROLE kn_platform GRANT USAGE, SELECT ON SEQUENCES TO %I',
        session_user);
END
$$;

-- The tenant itself: self-scoped (its policy compares id with the binding). Only the columns
-- TenantScope needs; slice p1/03 adds status and its lifecycle, later slices the rest.
CREATE TABLE tenant (
    id uuid PRIMARY KEY,
    slug text NOT NULL UNIQUE CHECK (char_length(slug) BETWEEN 1 AND 63),
    -- The tenant's Postgres schema for user collections (TenantScope; slice p1/07 names it).
    data_schema text NOT NULL UNIQUE CHECK (data_schema ~ '^[a-z_][a-z0-9_]{0,62}$'),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL
);
ALTER TABLE tenant ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY tenant FORCE ROW LEVEL SECURITY;

-- Per-tenant database logins (Q3): RLS scopes such a login to its tenant whatever its binding
-- says. A platform table: no policy and no privilege for the app role, so only kn_platform
-- (and kn_pinned_tenant(), below) reads it.
CREATE TABLE tenant_db_role (
    id uuid PRIMARY KEY,
    role_name text NOT NULL UNIQUE CHECK (char_length(role_name) BETWEEN 1 AND 63),
    pinned_tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX tenant_db_role_pinned_tenant_id ON tenant_db_role (pinned_tenant_id);
ALTER TABLE tenant_db_role ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY tenant_db_role FORCE ROW LEVEL SECURITY;
-- Undo the default privileges above for this table.
DO $$
BEGIN
    EXECUTE format('REVOKE ALL ON tenant_db_role FROM %I', session_user);
END
$$;

-- The tenant a pinned login belongs to; NULL for every other session. SECURITY DEFINER (owned
-- by kn_platform, BYPASSRLS) so it can read tenant_db_role, which nobody else can.
CREATE FUNCTION kn_pinned_tenant() RETURNS uuid
    LANGUAGE sql STABLE SECURITY DEFINER
    SET search_path = pg_catalog, public
AS $$
    SELECT pinned_tenant_id FROM public.tenant_db_role WHERE role_name = session_user
$$;
REVOKE ALL ON FUNCTION kn_pinned_tenant() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION kn_pinned_tenant() TO PUBLIC;

-- The policy contract. Every tenant table has exactly this policy on tenant_id; tenant has it
-- on id. An empty or unset binding is NULL and matches no row.
CREATE POLICY tenant_isolation ON tenant FOR ALL
    USING (id = COALESCE((SELECT kn_pinned_tenant()),
                         NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (id = COALESCE((SELECT kn_pinned_tenant()),
                              NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
