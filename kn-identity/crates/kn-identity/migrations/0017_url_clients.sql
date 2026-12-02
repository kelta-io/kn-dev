-- kn-dev spec p8/07 C12, C13: URL clients (OAuth Client ID Metadata Documents) and
-- resource-bound tokens.

-- C12: a consent row holds the resources approved (a union, as scopes) and, for a URL client,
-- its `client_name` at approval. A URL client's id is at most 512 characters; a resource-only
-- consent holds no scope.
ALTER TABLE identity.app_consent
    ADD COLUMN resources text[] NOT NULL DEFAULT '{}'
        CHECK (cardinality(resources) <= 32 AND identity.scopes_distinct(resources)),
    ADD COLUMN client_name text CHECK (client_name IS NULL OR char_length(client_name) BETWEEN 1 AND 100);
ALTER TABLE identity.app_consent DROP CONSTRAINT app_consent_client_id_check;
ALTER TABLE identity.app_consent ADD CONSTRAINT app_consent_client_id_check
    CHECK (char_length(client_id) BETWEEN 1 AND 512);
ALTER TABLE identity.app_consent DROP CONSTRAINT app_consent_scopes_check;
ALTER TABLE identity.app_consent ADD CONSTRAINT app_consent_scopes_check CHECK (
    cardinality(scopes) BETWEEN 0 AND 4
    AND scopes <@ ARRAY['openid', 'profile', 'email', 'api']::text[]
    AND identity.scopes_distinct(scopes));
ALTER TABLE identity.app_consent ADD CONSTRAINT app_consent_approves_something
    CHECK (cardinality(scopes) > 0 OR cardinality(resources) > 0);

-- C13: the grant binds the resource its code was issued for.
ALTER TABLE identity.grant ADD COLUMN resource text CHECK (resource IS NULL OR char_length(resource) BETWEEN 9 AND 2048);

-- C13: a refresh refused because URL clients are off or the host is no longer allowed, or because
-- the resource route is gone.
ALTER TABLE identity.grant DROP CONSTRAINT grant_revoke_reason_check;
ALTER TABLE identity.grant ADD CONSTRAINT grant_revoke_reason_check CHECK (
    revoke_reason IN ('sign-out', 'refresh-reuse', 'code-reuse', 'client-revoke', 'password-change',
                     'user-inactive', 'tenant-inactive', 'admin-reset', 'client-deleted', 'client-inactive',
                     'client-changed', 'admin-revoke', 'grant-limit', 'identity-unlinked', 'mfa-reset',
                     'consent-withdrawn', 'consent-missing', 'dpop-mismatch', 'user-revoke',
                     'signed-out-everywhere', 'device-code-reuse', 'client-not-allowed', 'resource-gone'));
