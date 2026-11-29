-- Native sign-in (kn-dev spec p8/03): the DPoP key a refresh family is bound to (R6), what a grant
-- records for the caller's device-session listing (R12), the superseded successor of a retried
-- rotation (R9), the device grant's `grant_type` (R18) and the revoke reasons of R8, R18, R22, R23.

ALTER TABLE identity.grant
    ADD COLUMN dpop_jkt text CHECK (dpop_jkt IS NULL OR dpop_jkt ~ '^[A-Za-z0-9_-]{43}$'),
    ADD COLUMN user_agent text CHECK (user_agent IS NULL OR octet_length(user_agent) <= 256),
    ADD COLUMN last_used_at timestamptz;

ALTER TABLE identity.grant_token ADD COLUMN superseded_at timestamptz;

-- R12: existing grants were last used when their newest generation was issued.
UPDATE identity.grant g SET last_used_at = (
    SELECT max(t.created_at) FROM identity.grant_token t WHERE t.grant_id = g.id AND t.tenant_id = g.tenant_id
);
UPDATE identity.grant SET last_used_at = created_at WHERE last_used_at IS NULL;
ALTER TABLE identity.grant ALTER COLUMN last_used_at SET DEFAULT now();
ALTER TABLE identity.grant ALTER COLUMN last_used_at SET NOT NULL;

ALTER TABLE identity.grant DROP CONSTRAINT grant_grant_type_check;
ALTER TABLE identity.grant ADD CONSTRAINT grant_grant_type_check
    CHECK (grant_type IN ('authorization_code', 'password', 'jwt-bearer', 'client_credentials', 'device_code'));

ALTER TABLE identity.grant DROP CONSTRAINT grant_revoke_reason_check;
ALTER TABLE identity.grant ADD CONSTRAINT grant_revoke_reason_check CHECK (
    revoke_reason IN ('sign-out', 'refresh-reuse', 'code-reuse', 'client-revoke', 'password-change',
                     'user-inactive', 'tenant-inactive', 'admin-reset', 'client-deleted', 'client-inactive',
                     'client-changed', 'admin-revoke', 'grant-limit', 'identity-unlinked', 'mfa-reset',
                     'consent-withdrawn', 'consent-missing', 'dpop-mismatch', 'user-revoke',
                     'signed-out-everywhere', 'device-code-reuse'));

-- R21: the caller's device sessions, newest use first.
CREATE INDEX grant_user_last_used ON identity.grant (tenant_id, user_id, last_used_at DESC, id DESC)
    WHERE revoked_at IS NULL AND refresh_expires_at IS NOT NULL;
