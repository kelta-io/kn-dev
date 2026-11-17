-- Connected apps (kn-dev spec p5/08).
--
-- C5: an app's client secrets, at most two per app (`slot` 1 or 2), each stored as its verifier:
-- the HMAC-SHA-256 of the secret under `KN_IDENTITY_HASH_KEY` (`hmac-sha256`, 32 bytes), or a
-- migrated bcrypt hash (`bcrypt`, 59 to 60 bytes, written only by Phase 7's importer and replaced by
-- the HMAC at its first successful check, C8). `hint` is the secret's last four characters and
-- `expires_at` its end; both are null only on a migrated row, as is `created_by`.

CREATE TABLE identity.connected_app_secret (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES public.tenant (id) ON DELETE RESTRICT,
    app_id uuid NOT NULL,
    client_id text NOT NULL CHECK (char_length(client_id) BETWEEN 1 AND 100),
    slot smallint NOT NULL CHECK (slot IN (1, 2)),
    scheme text NOT NULL CHECK (scheme IN ('hmac-sha256', 'bcrypt')),
    verifier bytea NOT NULL,
    hint text CHECK (hint IS NULL OR char_length(hint) = 4),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    expires_at timestamptz,
    last_used_at timestamptz,
    updated_at timestamptz NOT NULL,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, client_id, slot),
    CHECK (
        (scheme = 'hmac-sha256' AND octet_length(verifier) = 32)
        OR (scheme = 'bcrypt' AND octet_length(verifier) BETWEEN 59 AND 60)
    )
);
CREATE INDEX connected_app_secret_app ON identity.connected_app_secret (tenant_id, app_id);

ALTER TABLE identity.connected_app_secret ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY identity.connected_app_secret FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON identity.connected_app_secret FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

-- C19: how each grant was issued. The backfill: `kn-module-host`'s grants are the JWT bearer grant
-- (service and delegated tokens), a grant with no code is a direct login, the rest came from a code.
ALTER TABLE identity.grant ADD COLUMN grant_type text;
UPDATE identity.grant SET grant_type = CASE
    WHEN client_id = 'kn-module-host' THEN 'jwt-bearer'
    WHEN code_hash IS NULL THEN 'password'
    ELSE 'authorization_code'
END;
ALTER TABLE identity.grant
    ALTER COLUMN grant_type SET NOT NULL,
    ADD CONSTRAINT grant_grant_type_check
        CHECK (grant_type IN ('authorization_code', 'password', 'jwt-bearer', 'client_credentials'));

-- The grants list (C20) and the revocations of an app's grants (C10, C12).
CREATE INDEX grant_client_created ON identity.grant (tenant_id, client_id, created_at DESC);
CREATE INDEX grant_client_open ON identity.grant (tenant_id, client_id) WHERE revoked_at IS NULL;

-- C10, C12, C21: the reasons that end an app's grants.
ALTER TABLE identity.grant DROP CONSTRAINT grant_revoke_reason_check;
ALTER TABLE identity.grant ADD CONSTRAINT grant_revoke_reason_check CHECK (
    revoke_reason IN ('sign-out', 'refresh-reuse', 'code-reuse', 'client-revoke', 'password-change',
                     'user-inactive', 'tenant-inactive', 'admin-reset', 'client-deleted', 'client-inactive',
                     'client-changed', 'admin-revoke', 'grant-limit'));
