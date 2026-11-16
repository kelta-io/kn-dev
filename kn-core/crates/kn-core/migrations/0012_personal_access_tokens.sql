-- Personal access tokens (spec p2/01 → Store): a tenant table, not a collection. Only the
-- SHA-256 of a token is stored (32 bytes); a revoke keeps the row. Written only by
-- core_identity_data::pats in a TenantTx.

CREATE TABLE personal_access_token (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    user_id uuid NOT NULL,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 200 AND name !~ '[[:cntrl:]]'),
    token_prefix text NOT NULL CHECK (token_prefix ~ '^klt_[A-Za-z0-9]{4}$'),
    token_hash bytea NOT NULL CHECK (octet_length(token_hash) = 32),
    expires_at timestamptz NOT NULL,
    last_used_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    revoked_at timestamptz,
    revoked_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (token_hash),
    FOREIGN KEY (tenant_id, user_id) REFERENCES platform_user (tenant_id, id) ON DELETE RESTRICT
);

-- A name is unique among the user's tokens that are not revoked (C3).
CREATE UNIQUE INDEX personal_access_token_live_name ON personal_access_token (tenant_id, user_id, name)
    WHERE revoked_at IS NULL;
CREATE INDEX personal_access_token_user ON personal_access_token (tenant_id, user_id, created_at DESC);

ALTER TABLE personal_access_token ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY personal_access_token FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON personal_access_token FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
