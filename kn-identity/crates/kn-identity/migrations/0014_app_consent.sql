-- Consent for third-party apps (kn-dev spec p5/09 C10, C16).
--
-- One row per (tenant, user, app client): the scopes the user approved for that app. Written only
-- under the user lock (an approval's upsert, a withdrawal); the app's reconcile and the user rule
-- delete rows without it (C10, C12). The token endpoint re-reads the row at every code redemption
-- and refresh of an app that requires consent (C9).

-- Whether `scopes` holds no value twice (a CHECK cannot hold a subquery).
CREATE FUNCTION identity.scopes_distinct(scopes text[]) RETURNS boolean
    LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE
    SET search_path = pg_catalog
AS $$ SELECT cardinality(scopes) = (SELECT count(DISTINCT s) FROM unnest(scopes) AS s) $$;

CREATE TABLE identity.app_consent (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES public.tenant (id) ON DELETE RESTRICT,
    user_id uuid NOT NULL,
    client_id text NOT NULL CHECK (char_length(client_id) BETWEEN 1 AND 100),
    scopes text[] NOT NULL CHECK (
        cardinality(scopes) BETWEEN 1 AND 4
        AND scopes <@ ARRAY['openid', 'profile', 'email', 'api']::text[]
        AND identity.scopes_distinct(scopes)),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, user_id, client_id),
    FOREIGN KEY (tenant_id, user_id) REFERENCES public.platform_user (tenant_id, id) ON DELETE RESTRICT
);
CREATE INDEX app_consent_client ON identity.app_consent (tenant_id, client_id);
CREATE INDEX app_consent_user_updated ON identity.app_consent (tenant_id, user_id, updated_at DESC, id DESC);

ALTER TABLE identity.app_consent ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY identity.app_consent FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON identity.app_consent FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

-- C12, C9: a withdrawal and a refresh without consent end grants.
ALTER TABLE identity.grant DROP CONSTRAINT grant_revoke_reason_check;
ALTER TABLE identity.grant ADD CONSTRAINT grant_revoke_reason_check CHECK (
    revoke_reason IN ('sign-out', 'refresh-reuse', 'code-reuse', 'client-revoke', 'password-change',
                     'user-inactive', 'tenant-inactive', 'admin-reset', 'client-deleted', 'client-inactive',
                     'client-changed', 'admin-revoke', 'grant-limit', 'identity-unlinked', 'mfa-reset',
                     'consent-withdrawn', 'consent-missing'));
