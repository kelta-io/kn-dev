-- Kelta Next core schema 0097 (kn-dev spec p5/06): OIDC federation.
--
-- `oidc_provider` is the `oidc-providers` collection: a tenant's external OpenID Providers. The
-- client secret is never here: `credential` names a tenant credential of type `oidc-client`. The
-- discovered columns are written only by discovery (`PlatformWriter::OIDC_DISCOVERY`); a provider
-- is ready while `discovered_at` is set. `issuer` is compared byte for byte, so its unique index is
-- on the value as written.
--
-- `oidc_provider_state` holds what is not the item: when a discovery was last requested, for the
-- `oidc-provider-discoveries` cooldown. No system collection maps to it.
--
-- `auth_method.profiles` (spec p5/06 C15): the profiles a method is offered to, null for every one.
--
-- The lockout guard (spec p5/02 C3, amended by p5/06): at commit the tenant keeps at least one
-- usable method, `kn_auth_methods_usable`. Core checks it before commit on every writing path that
-- can change it (`409 AUTH_METHODS_LOCKOUT`); the deferred constraint triggers below are the
-- backstop for a path that skipped it. A write to a table other than `auth_method` is judged only
-- for a tenant that has an `auth_method` row: a tenant that was never seeded is not made worse.
CREATE TABLE oidc_provider (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (name ~ '^[a-z][a-z0-9-]*$' AND char_length(name) <= 63),
    display_name text NOT NULL CHECK (char_length(display_name) BETWEEN 1 AND 100),
    issuer text NOT NULL CHECK (char_length(issuer) BETWEEN 1 AND 500),
    client_id text NOT NULL CHECK (char_length(client_id) BETWEEN 1 AND 255),
    credential text NOT NULL CHECK (char_length(credential) <= 100),
    scopes jsonb NOT NULL DEFAULT '["email","openid","profile"]'::jsonb,
    link_rule text NOT NULL DEFAULT 'confirm-password'
        CHECK (link_rule IN ('verified-email', 'confirm-password', 'never')),
    email_trust text NOT NULL DEFAULT 'claim' CHECK (email_trust IN ('claim', 'asserted')),
    discovery_status text NOT NULL DEFAULT 'pending' CHECK (discovery_status IN ('pending', 'discovered', 'error')),
    discovery_error text CHECK (char_length(discovery_error) <= 63),
    discovered_at timestamptz,
    authorization_endpoint text CHECK (char_length(authorization_endpoint) <= 500),
    token_endpoint text CHECK (char_length(token_endpoint) <= 500),
    jwks_uri text CHECK (char_length(jwks_uri) <= 500),
    token_endpoint_auth_method text
        CHECK (token_endpoint_auth_method IN ('client_secret_basic', 'client_secret_post')),
    id_token_signing_algs jsonb,
    iss_parameter_supported boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name),
    UNIQUE (tenant_id, issuer)
);

CREATE TABLE oidc_provider_state (
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    provider_id uuid NOT NULL,
    discovery_requested_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, provider_id),
    FOREIGN KEY (tenant_id, provider_id) REFERENCES oidc_provider (tenant_id, id) ON DELETE CASCADE
);

DO $$
DECLARE
    name text;
BEGIN
    FOREACH name IN ARRAY ARRAY['oidc_provider', 'oidc_provider_state'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', name);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', name);
        EXECUTE format($p$CREATE POLICY tenant_isolation ON %I FOR ALL
            USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
            WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))$p$, name);
    END LOOP;
END $$;

ALTER TABLE auth_method ADD COLUMN profiles jsonb;

-- A usable method (spec p5/06 → The lockout guard): enabled; `user_types` holds `INTERNAL`; its
-- kind names no provider, or the provider is ready and names an active credential that holds a
-- secret; `profiles` is null, or names a profile that holds `MANAGE_USERS` and that some `ACTIVE`
-- `INTERNAL` user holds. Read under the caller's row security: the tenant's own rows only.
CREATE FUNCTION kn_auth_methods_usable(t uuid) RETURNS boolean
    LANGUAGE sql STABLE AS $$
    SELECT EXISTS (
        SELECT 1 FROM auth_method m
        WHERE m.tenant_id = t AND m.enabled AND m.user_types ? 'INTERNAL'
          AND (m.provider IS NULL OR EXISTS (
              SELECT 1 FROM oidc_provider p
              JOIN credential c ON c.tenant_id = p.tenant_id AND c.name = p.credential
              JOIN credential_secret s ON s.tenant_id = c.tenant_id AND s.credential_id = c.id
              WHERE p.tenant_id = m.tenant_id AND p.name = m.provider
                AND p.discovered_at IS NOT NULL AND c.active))
          AND (m.profiles IS NULL OR EXISTS (
              SELECT 1 FROM profile pr
              WHERE pr.tenant_id = m.tenant_id AND m.profiles ? pr.name
                AND EXISTS (
                    SELECT 1 FROM profile_system_permission g
                    JOIN permission k ON k.tenant_id = g.tenant_id AND k.name = g.permission_name
                    WHERE g.tenant_id = pr.tenant_id AND g.profile_id = pr.id
                      AND g.permission_name = 'MANAGE_USERS')
                AND EXISTS (
                    SELECT 1 FROM platform_user u
                    WHERE u.tenant_id = pr.tenant_id AND u.profile_id = pr.id
                      AND u.status = 'ACTIVE' AND u.user_type = 'INTERNAL')))
    )
$$;

CREATE OR REPLACE FUNCTION auth_method_lockout_check() RETURNS trigger
    LANGUAGE plpgsql AS $$
DECLARE
    t uuid := COALESCE(NEW.tenant_id, OLD.tenant_id);
BEGIN
    -- A provider or credential write changes nothing while no method names a provider, and a
    -- profile, grant, permission or user write nothing while no method names profiles: return
    -- before reading the other tables, so such a write never waits on their locks.
    IF TG_TABLE_NAME IN ('oidc_provider', 'credential', 'credential_secret')
       AND NOT EXISTS (SELECT 1 FROM auth_method WHERE tenant_id = t AND provider IS NOT NULL) THEN
        RETURN NULL;
    END IF;
    IF TG_TABLE_NAME IN ('profile', 'profile_system_permission', 'permission', 'platform_user')
       AND NOT EXISTS (SELECT 1 FROM auth_method WHERE tenant_id = t AND profiles IS NOT NULL) THEN
        RETURN NULL;
    END IF;
    IF EXISTS (SELECT 1 FROM tenant WHERE id = t)
       AND (TG_TABLE_NAME = 'auth_method' OR EXISTS (SELECT 1 FROM auth_method WHERE tenant_id = t))
       AND NOT kn_auth_methods_usable(t) THEN
        RAISE EXCEPTION 'AUTH_METHODS_LOCKOUT: the tenant would have no usable INTERNAL sign-in method'
            USING ERRCODE = '23514';
    END IF;
    RETURN NULL;
END;
$$;

CREATE CONSTRAINT TRIGGER oidc_provider_lockout
    AFTER UPDATE OF issuer, credential, discovered_at OR DELETE ON oidc_provider
    DEFERRABLE INITIALLY DEFERRED
    FOR EACH ROW EXECUTE FUNCTION auth_method_lockout_check();

CREATE CONSTRAINT TRIGGER credential_lockout
    AFTER UPDATE OF active, name OR DELETE ON credential
    DEFERRABLE INITIALLY DEFERRED
    FOR EACH ROW EXECUTE FUNCTION auth_method_lockout_check();

CREATE CONSTRAINT TRIGGER credential_secret_lockout
    AFTER DELETE ON credential_secret
    DEFERRABLE INITIALLY DEFERRED
    FOR EACH ROW EXECUTE FUNCTION auth_method_lockout_check();

CREATE CONSTRAINT TRIGGER profile_lockout
    AFTER UPDATE OF name OR DELETE ON profile
    DEFERRABLE INITIALLY DEFERRED
    FOR EACH ROW EXECUTE FUNCTION auth_method_lockout_check();

CREATE CONSTRAINT TRIGGER profile_system_permission_lockout
    AFTER UPDATE OR DELETE ON profile_system_permission
    DEFERRABLE INITIALLY DEFERRED
    FOR EACH ROW EXECUTE FUNCTION auth_method_lockout_check();

CREATE CONSTRAINT TRIGGER permission_lockout
    AFTER UPDATE OF name OR DELETE ON permission
    DEFERRABLE INITIALLY DEFERRED
    FOR EACH ROW EXECUTE FUNCTION auth_method_lockout_check();

CREATE CONSTRAINT TRIGGER platform_user_lockout
    AFTER UPDATE OF profile_id, status, user_type OR DELETE ON platform_user
    DEFERRABLE INITIALLY DEFERRED
    FOR EACH ROW EXECUTE FUNCTION auth_method_lockout_check();
