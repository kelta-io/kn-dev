-- Delegated tokens (kn-dev spec p5/01 C9, C16). A delegated grant is an `identity.grant` of the
-- reserved client `kn-module-host` whose `user_id` is the caller and whose `actor_user_id` is the
-- install's service principal (RFC 8693 §4.1 `act.sub`). `source_type` and `source_ref` name the
-- caller's credential the token was minted from: `access-token` and the source token's `jti`, or
-- `pat` and the PAT's id. All three are null on every other grant, and set together on a delegated
-- one. Each mint adds one `identity.grant_token` with the request's `assertion_jti` (0005).

ALTER TABLE identity.grant
    ADD COLUMN actor_user_id uuid,
    ADD COLUMN source_type text CHECK (source_type IN ('access-token', 'pat')),
    ADD COLUMN source_ref text CHECK (source_ref IS NULL OR length(source_ref) BETWEEN 1 AND 100),
    ADD CONSTRAINT grant_delegation_complete CHECK (
        (actor_user_id IS NULL AND source_type IS NULL AND source_ref IS NULL)
        OR (actor_user_id IS NOT NULL AND source_type IS NOT NULL AND source_ref IS NOT NULL
            AND actor_user_id <> user_id AND client_id = 'kn-module-host')
    ),
    ADD CONSTRAINT grant_actor_user FOREIGN KEY (tenant_id, actor_user_id)
        REFERENCES public.platform_user (tenant_id, id) ON DELETE RESTRICT;

-- One live delegated grant per caller, principal and source (C9).
CREATE UNIQUE INDEX grant_delegated_live ON identity.grant (tenant_id, user_id, actor_user_id, source_type, source_ref)
    WHERE revoked_at IS NULL AND actor_user_id IS NOT NULL;

-- The revoke cascade (C16): the principal's delegated grants when it leaves `ACTIVE`, and the
-- delegated grants of a revoked access-token source.
CREATE INDEX grant_delegated_actor ON identity.grant (tenant_id, actor_user_id)
    WHERE revoked_at IS NULL AND actor_user_id IS NOT NULL;
CREATE INDEX grant_delegated_source ON identity.grant (tenant_id, user_id, source_ref)
    WHERE revoked_at IS NULL AND source_type = 'access-token';
