-- kn-identity's private schema `identity` (spec p1/09a → Storage; spec p1/09b → Storage for
-- `grant` and `grant_token`). Conventions of spec p1/02: tenant tables carry tenant_id, reference
-- core's rows by (tenant_id, …) ON DELETE RESTRICT, have UNIQUE (tenant_id, id) and the one
-- tenant_isolation policy with RLS forced; the platform table has RLS forced and no policy, so
-- only a PlatformTx (kn_platform, BYPASSRLS) reads it. Applied by `kn migrate` after core's
-- migrations, with history table _kn_migrations_identity (spec p1/02 Q5, Q7).

CREATE SCHEMA identity;

-- The app role reaches the schema; table privileges come from core's default privileges for
-- kn_platform (spec p1/02 R18: the grantee is session_user, never a fixed name).
DO $$
BEGIN
    EXECUTE format('GRANT USAGE ON SCHEMA identity TO %I', session_user);
END
$$;

-- A user's password (09a: claim and bootstrap write it; sign-in reads it and counts failures).
CREATE TABLE identity.password_credential (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES public.tenant (id) ON DELETE RESTRICT,
    user_id uuid NOT NULL,
    password_hash text NOT NULL CHECK (password_hash <> ''),
    failed_attempts integer NOT NULL DEFAULT 0 CHECK (failed_attempts >= 0),
    locked_until timestamptz,
    password_set_at timestamptz NOT NULL,
    force_change boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, user_id),
    FOREIGN KEY (tenant_id, user_id) REFERENCES public.platform_user (tenant_id, id) ON DELETE RESTRICT
);

-- A one-time link that lets a user set a first password. Only the SHA-256 of the token is stored.
CREATE TABLE identity.claim_link (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES public.tenant (id) ON DELETE RESTRICT,
    user_id uuid NOT NULL,
    token_hash bytea NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32),
    login text NOT NULL,
    expires_at timestamptz NOT NULL,
    created_by_tenant_id uuid,
    created_by_user_id uuid,
    minted_by_platform_admin boolean NOT NULL,
    redeemed_at timestamptz,
    revoked_at timestamptz,
    revoke_reason text CHECK (revoke_reason IN ('superseded', 'user-changed', 'grant-holder', 'credential-reset')),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, user_id) REFERENCES public.platform_user (tenant_id, id) ON DELETE RESTRICT,
    CHECK (redeemed_at IS NULL OR revoked_at IS NULL),
    CHECK ((revoked_at IS NULL) = (revoke_reason IS NULL))
);
-- At most one open link per user (single use, Claim links).
CREATE UNIQUE INDEX claim_link_one_open ON identity.claim_link (tenant_id, user_id)
    WHERE redeemed_at IS NULL AND revoked_at IS NULL;

-- A confidential client's secret: HMAC-SHA-256 under KN_IDENTITY_HASH_KEY (Clients). Platform.
CREATE TABLE identity.client_secret (
    id uuid PRIMARY KEY,
    client_id text NOT NULL UNIQUE CHECK (char_length(client_id) BETWEEN 1 AND 100),
    secret_hash bytea NOT NULL CHECK (octet_length(secret_hash) = 32),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL
);

-- One authorization of one client for one user (spec p1/09b → Storage).
CREATE TABLE identity.grant (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES public.tenant (id) ON DELETE RESTRICT,
    user_id uuid NOT NULL,
    client_id text NOT NULL,
    session_sid uuid,
    code_hash bytea UNIQUE CHECK (code_hash IS NULL OR octet_length(code_hash) = 32),
    scope text[] NOT NULL,
    auth_time timestamptz NOT NULL,
    acr text,
    refresh_expires_at timestamptz,
    expires_at timestamptz NOT NULL,
    revoked_at timestamptz,
    revoke_reason text CHECK (revoke_reason IN ('sign-out', 'refresh-reuse', 'code-reuse', 'client-revoke',
                                                'password-change', 'user-inactive', 'tenant-inactive')),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, user_id) REFERENCES public.platform_user (tenant_id, id) ON DELETE RESTRICT,
    CHECK ((revoked_at IS NULL) = (revoke_reason IS NULL))
);
CREATE INDEX grant_user_open ON identity.grant (tenant_id, user_id) WHERE revoked_at IS NULL;
CREATE INDEX grant_session_open ON identity.grant (tenant_id, session_sid) WHERE revoked_at IS NULL;
CREATE INDEX grant_expires ON identity.grant (expires_at);

-- One issue of tokens for a grant; generation 0 is the code redemption or the direct login.
CREATE TABLE identity.grant_token (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES public.tenant (id) ON DELETE RESTRICT,
    grant_id uuid NOT NULL,
    generation integer NOT NULL CHECK (generation >= 0),
    access_jti uuid NOT NULL UNIQUE,
    access_expires_at timestamptz NOT NULL,
    refresh_hash bytea UNIQUE CHECK (refresh_hash IS NULL OR octet_length(refresh_hash) = 32),
    refresh_expires_at timestamptz,
    rotated_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (grant_id, generation),
    FOREIGN KEY (tenant_id, grant_id) REFERENCES identity.grant (tenant_id, id) ON DELETE CASCADE,
    CHECK ((refresh_hash IS NULL) = (refresh_expires_at IS NULL))
);

-- RLS: forced everywhere; the tenant tables get the one policy form, the platform table none.
DO $$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['password_credential', 'claim_link', 'grant', 'grant_token'] LOOP
        EXECUTE format('ALTER TABLE identity.%I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE ONLY identity.%I FORCE ROW LEVEL SECURITY', t);
        EXECUTE format(
            'CREATE POLICY tenant_isolation ON identity.%I FOR ALL '
            'USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()), '
            'NULLIF(current_setting(''app.current_tenant_id'', true), '''')::uuid)) '
            'WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()), '
            'NULLIF(current_setting(''app.current_tenant_id'', true), '''')::uuid))', t);
    END LOOP;
    ALTER TABLE identity.client_secret ENABLE ROW LEVEL SECURITY;
    ALTER TABLE ONLY identity.client_secret FORCE ROW LEVEL SECURITY;
END
$$;
