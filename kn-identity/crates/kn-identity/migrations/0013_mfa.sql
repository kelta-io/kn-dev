-- Multi-factor authentication (kn-dev spec p5/05 C5, C11, C12, C18).
--
-- One TOTP factor per user. The seed is sealed (AES-256-GCM under a key derived from
-- KELTA_ENCRYPTION_KEY, `key_id` naming which) and bound to its row by the AAD, so a copied value
-- does not open. Recovery codes are HMAC-SHA-256 under KN_IDENTITY_HASH_KEY, found by their hash.
-- No API serves a seed, a hash, `key_id` or `last_step`.

CREATE TABLE identity.mfa_factor (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES public.tenant (id) ON DELETE RESTRICT,
    user_id uuid NOT NULL,
    kind text NOT NULL CHECK (kind = 'totp'),
    seed_sealed bytea NOT NULL CHECK (octet_length(seed_sealed) BETWEEN 28 AND 512),
    key_id text NOT NULL CHECK (key_id ~ '^[0-9a-f]{8}$'),
    last_step bigint NOT NULL,
    failed_attempts integer NOT NULL DEFAULT 0 CHECK (failed_attempts >= 0),
    lock_count integer NOT NULL DEFAULT 0 CHECK (lock_count >= 0),
    locked_until timestamptz,
    lock_notice_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    last_used_at timestamptz,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, user_id),
    FOREIGN KEY (tenant_id, user_id) REFERENCES public.platform_user (tenant_id, id) ON DELETE RESTRICT
);

CREATE TABLE identity.mfa_recovery_code (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES public.tenant (id) ON DELETE RESTRICT,
    factor_id uuid NOT NULL,
    code_hash bytea NOT NULL CHECK (octet_length(code_hash) = 32),
    used_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, factor_id, code_hash),
    FOREIGN KEY (tenant_id, factor_id) REFERENCES identity.mfa_factor (tenant_id, id) ON DELETE CASCADE
);

DO $$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['mfa_factor', 'mfa_recovery_code'] LOOP
        EXECUTE format('ALTER TABLE identity.%I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE ONLY identity.%I FORCE ROW LEVEL SECURITY', t);
        EXECUTE format('CREATE POLICY tenant_isolation ON identity.%I FOR ALL '
            'USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()), NULLIF(current_setting(''app.current_tenant_id'', true), '''')::uuid)) '
            'WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()), NULLIF(current_setting(''app.current_tenant_id'', true), '''')::uuid))', t);
    END LOOP;
END
$$;

-- C18: the ID token's `amr` (RFC 8176 values) of the session a grant was signed in with, kept
-- through refreshes. Empty on every grant made before this migration.
ALTER TABLE identity.grant ADD COLUMN amr text[] NOT NULL DEFAULT '{}'
    CHECK (cardinality(amr) <= 16);

-- C11: a reset ends the user's grants.
ALTER TABLE identity.grant DROP CONSTRAINT grant_revoke_reason_check;
ALTER TABLE identity.grant ADD CONSTRAINT grant_revoke_reason_check CHECK (
    revoke_reason IN ('sign-out', 'refresh-reuse', 'code-reuse', 'client-revoke', 'password-change',
                     'user-inactive', 'tenant-inactive', 'admin-reset', 'client-deleted', 'client-inactive',
                     'client-changed', 'admin-revoke', 'grant-limit', 'identity-unlinked', 'mfa-reset'));

-- C12: the three linkless notices, beside p5/03's (0011) and p5/10's (0012) purposes.
ALTER TABLE identity.delivery_intent DROP CONSTRAINT delivery_intent_purpose_check;
ALTER TABLE identity.delivery_intent ADD CONSTRAINT delivery_intent_purpose_check
    CHECK (purpose IN ('FIRST_PASSWORD', 'ADMIN_RESET', 'PASSWORD_CHANGED', 'ACCOUNT_LOCKED', 'ACCOUNT_UNLOCKED',
                       'PASSWORD_RESET', 'EMAIL_VERIFICATION', 'MAGIC_LINK', 'PORTAL_INVITE', 'MFA_ENROLLED', 'MFA_RESET', 'MFA_LOCKED'));
ALTER TABLE identity.delivery_intent DROP CONSTRAINT delivery_intent_template_check;
ALTER TABLE identity.delivery_intent ADD CONSTRAINT delivery_intent_template_check
    CHECK ((purpose = 'FIRST_PASSWORD' AND template_key = 'user.invite')
        OR (purpose = 'ADMIN_RESET' AND template_key = 'user.password_reset')
        OR (purpose = 'PASSWORD_CHANGED' AND template_key = 'user.password_changed')
        OR (purpose = 'ACCOUNT_LOCKED' AND template_key = 'user.account_locked')
        OR (purpose = 'ACCOUNT_UNLOCKED' AND template_key = 'user.account_unlocked')
        OR (purpose = 'PASSWORD_RESET' AND template_key = 'user.password_recovery')
        OR (purpose = 'EMAIL_VERIFICATION' AND template_key = 'user.email_verification')
        OR (purpose = 'MAGIC_LINK' AND template_key = 'user.magic_link')
        OR (purpose = 'PORTAL_INVITE' AND template_key = 'user.portal_invite')
        OR (purpose = 'MFA_ENROLLED' AND template_key = 'user.mfa_enrolled')
        OR (purpose = 'MFA_RESET' AND template_key = 'user.mfa_reset')
        OR (purpose = 'MFA_LOCKED' AND template_key = 'user.mfa_locked'));
