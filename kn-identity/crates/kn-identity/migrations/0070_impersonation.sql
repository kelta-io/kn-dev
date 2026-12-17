-- Kn-dev spec p10/14 R41, R42, R43, R53: a staff impersonation is an `identity.grant` of the
-- reserved client `kn-impersonation`. Its `user_id` is the target, its `actor_user_id` the staff
-- user (as a delegated grant's is the install's principal), `source_type` `impersonation` and
-- `source_ref` the staff user's own grant (the one their request came through), which
-- `source_grant_id` names too so the revoke cascade reads it by index. `impersonation_mode` and
-- `impersonation_reason` are set with them and on no other grant.
ALTER TABLE identity.grant DROP CONSTRAINT grant_source_type_check;
ALTER TABLE identity.grant ADD CONSTRAINT grant_source_type_check
    CHECK (source_type IN ('access-token', 'pat', 'impersonation'));
ALTER TABLE identity.grant DROP CONSTRAINT grant_delegation_complete;
ALTER TABLE identity.grant
    ADD COLUMN source_grant_id uuid,
    ADD COLUMN impersonation_ended_audited_at timestamptz,
    ADD COLUMN impersonation_mode text CHECK (impersonation_mode IN ('read-only', 'read-write')),
    ADD COLUMN impersonation_reason text
        CHECK (impersonation_reason IS NULL OR char_length(impersonation_reason) BETWEEN 10 AND 500),
    ADD CONSTRAINT grant_delegation_complete CHECK (
        (actor_user_id IS NULL AND source_type IS NULL AND source_ref IS NULL
            AND source_grant_id IS NULL AND impersonation_mode IS NULL AND impersonation_reason IS NULL
            AND impersonation_ended_audited_at IS NULL)
        OR (actor_user_id IS NOT NULL AND source_type IN ('access-token', 'pat') AND source_ref IS NOT NULL
            AND actor_user_id <> user_id AND client_id = 'kn-module-host'
            AND source_grant_id IS NULL AND impersonation_mode IS NULL AND impersonation_reason IS NULL
            AND impersonation_ended_audited_at IS NULL)
        OR (actor_user_id IS NOT NULL AND source_type = 'impersonation' AND source_ref IS NOT NULL
            AND actor_user_id <> user_id AND client_id = 'kn-impersonation' AND source_grant_id IS NOT NULL
            AND impersonation_mode IS NOT NULL AND impersonation_reason IS NOT NULL)
    );
-- The cascade of the actor's own grant ending (R53), and the actor's live list (R42, R43).
CREATE INDEX grant_impersonation_source ON identity.grant (tenant_id, source_grant_id)
    WHERE revoked_at IS NULL AND source_grant_id IS NOT NULL;

-- The revoke reasons of an impersonation's own endings (R44, R43, R53); the cascade of another
-- grant's ending carries that grant's reason.
ALTER TABLE identity.grant DROP CONSTRAINT grant_revoke_reason_check;
ALTER TABLE identity.grant ADD CONSTRAINT grant_revoke_reason_check CHECK (
    revoke_reason IN ('sign-out', 'refresh-reuse', 'code-reuse', 'client-revoke', 'password-change',
                     'user-inactive', 'tenant-inactive', 'admin-reset', 'client-deleted', 'client-inactive',
                     'client-changed', 'admin-revoke', 'grant-limit', 'identity-unlinked', 'mfa-reset',
                     'consent-withdrawn', 'consent-missing', 'dpop-mismatch', 'user-revoke',
                     'signed-out-everywhere', 'device-code-reuse', 'client-not-allowed', 'resource-gone',
                     'assignment-removed', 'assignment-suspended', 'node-suspended', 'binding-missing',
                     'assignment-switch', 'method-removed', 'user-anonymized', 'idp-logout',
                     'impersonation-ended', 'impersonation-superseded', 'impersonation-disabled',
                     'impersonation-permission-lost'));
