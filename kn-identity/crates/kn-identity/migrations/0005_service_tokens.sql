-- The service tokens of module principals (kn-dev spec p4/02 C20, C21). Each principal has one
-- live `identity.grant` of the reserved client `kn-module-host` (no session, no code, scope `{}`),
-- created at its first mint and revoked by `user-inactive`. Each mint of the internal JWT bearer
-- grant adds one `identity.grant_token` whose `assertion_jti` is the grant request's `jti`, so the
-- unique index refuses a replayed request in any tenant. Every other token's `assertion_jti` is
-- null.

ALTER TABLE identity.grant_token ADD COLUMN assertion_jti uuid;
CREATE UNIQUE INDEX grant_token_assertion_jti ON identity.grant_token (assertion_jti)
    WHERE assertion_jti IS NOT NULL;

-- The mint and the cleanup task read a tenant's `kn-module-host` grants.
CREATE INDEX grant_module_host ON identity.grant (tenant_id, user_id) WHERE client_id = 'kn-module-host';

-- `service-token.issued` is coalesced per principal (C25): the window keeps the last token's `jti`
-- and expiry for its closed event. Null for every other window.
ALTER TABLE identity.audit_window ADD COLUMN details jsonb;
