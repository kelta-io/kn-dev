-- Kn-dev spec p10/14 R22: a back-channel logout token from the identity provider ends the
-- sessions it names. The grant reason `idp-logout` joins the closed list.
ALTER TABLE identity.grant DROP CONSTRAINT grant_revoke_reason_check;
ALTER TABLE identity.grant ADD CONSTRAINT grant_revoke_reason_check CHECK (
    revoke_reason IN ('sign-out', 'refresh-reuse', 'code-reuse', 'client-revoke', 'password-change',
                     'user-inactive', 'tenant-inactive', 'admin-reset', 'client-deleted', 'client-inactive',
                     'client-changed', 'admin-revoke', 'grant-limit', 'identity-unlinked', 'mfa-reset',
                     'consent-withdrawn', 'consent-missing', 'dpop-mismatch', 'user-revoke',
                     'signed-out-everywhere', 'device-code-reuse', 'client-not-allowed', 'resource-gone',
                     'assignment-removed', 'assignment-suspended', 'node-suspended', 'binding-missing',
                     'assignment-switch', 'method-removed', 'user-anonymized', 'idp-logout'));
