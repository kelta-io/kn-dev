-- Password recovery and email verification (kn-dev spec p5/03): the claim link purposes
-- `PASSWORD_RESET` and `EMAIL_VERIFICATION`. A reset link sets the user's password (with or
-- without an existing credential); a verification link sets no credential. A reset link may
-- remember the pending sign-in request that asked for it (its KV key digest) and `sha256(binding)`
-- of that request's browser cookie (C5). At most two open links per user: one credential link and
-- one verification link (C6). Old checks were created unnamed in 0001 and 0003: found by
-- definition.

DO $$
DECLARE c text;
BEGIN
    FOR c IN SELECT conname FROM pg_constraint
              WHERE conrelid = 'identity.claim_link'::regclass AND contype = 'c'
                AND (pg_get_constraintdef(oid) LIKE '%''ADMIN_RESET''%'
                     OR pg_get_constraintdef(oid) LIKE '%''credential-reset''%')
    LOOP
        EXECUTE format('ALTER TABLE identity.claim_link DROP CONSTRAINT %I', c);
    END LOOP;
    FOR c IN SELECT conname FROM pg_constraint
              WHERE conrelid = 'identity.delivery_intent'::regclass AND contype = 'c'
                AND conname NOT IN ('delivery_intent_purpose_check', 'delivery_intent_template_check')
                AND (pg_get_constraintdef(oid) LIKE '%expires_at IS NOT NULL%'
                     OR pg_get_constraintdef(oid) LIKE '%link_id IS NOT NULL%')
                AND pg_get_constraintdef(oid) LIKE '%FIRST_PASSWORD%'
    LOOP
        EXECUTE format('ALTER TABLE identity.delivery_intent DROP CONSTRAINT %I', c);
    END LOOP;
END
$$;

ALTER TABLE identity.claim_link ADD CONSTRAINT claim_link_purpose_check
    CHECK (purpose IN ('FIRST_PASSWORD', 'ADMIN_RESET', 'PASSWORD_RESET', 'EMAIL_VERIFICATION'));
ALTER TABLE identity.claim_link ADD CONSTRAINT claim_link_revoke_reason_check
    CHECK (revoke_reason IN ('superseded', 'user-changed', 'grant-holder', 'credential-reset', 'not-recoverable'));

ALTER TABLE identity.claim_link
    ADD COLUMN pending_key text CHECK (pending_key ~ '^[0-9a-f]{64}$'),
    ADD COLUMN binding_hash text CHECK (binding_hash ~ '^[0-9a-f]{64}$');
ALTER TABLE identity.claim_link ADD CONSTRAINT claim_link_resume_columns CHECK (
    (pending_key IS NULL) = (binding_hash IS NULL)
    AND (purpose = 'PASSWORD_RESET' OR pending_key IS NULL));

-- C6: one open credential link and one open verification link per user.
DROP INDEX identity.claim_link_one_open;
CREATE UNIQUE INDEX claim_link_one_open ON identity.claim_link
    (tenant_id, user_id, (purpose = 'EMAIL_VERIFICATION'))
    WHERE redeemed_at IS NULL AND revoked_at IS NULL;

-- The throttles (→ The request, step 4; → The command) and the cleanup task (→ Retention).
CREATE INDEX claim_link_recovery_created ON identity.claim_link (tenant_id, purpose, created_at)
    WHERE purpose IN ('PASSWORD_RESET', 'EMAIL_VERIFICATION');
CREATE INDEX claim_link_recovery_spent ON identity.claim_link (tenant_id, updated_at)
    WHERE purpose IN ('PASSWORD_RESET', 'EMAIL_VERIFICATION')
      AND (redeemed_at IS NOT NULL OR revoked_at IS NOT NULL);

ALTER TABLE identity.delivery_intent DROP CONSTRAINT delivery_intent_purpose_check;
ALTER TABLE identity.delivery_intent ADD CONSTRAINT delivery_intent_purpose_check
    CHECK (purpose IN ('FIRST_PASSWORD', 'ADMIN_RESET', 'PASSWORD_CHANGED', 'ACCOUNT_LOCKED', 'ACCOUNT_UNLOCKED',
                       'PASSWORD_RESET', 'EMAIL_VERIFICATION'));
ALTER TABLE identity.delivery_intent DROP CONSTRAINT delivery_intent_template_check;
ALTER TABLE identity.delivery_intent ADD CONSTRAINT delivery_intent_template_check
    CHECK ((purpose = 'FIRST_PASSWORD' AND template_key = 'user.invite')
        OR (purpose = 'ADMIN_RESET' AND template_key = 'user.password_reset')
        OR (purpose = 'PASSWORD_CHANGED' AND template_key = 'user.password_changed')
        OR (purpose = 'ACCOUNT_LOCKED' AND template_key = 'user.account_locked')
        OR (purpose = 'ACCOUNT_UNLOCKED' AND template_key = 'user.account_unlocked')
        OR (purpose = 'PASSWORD_RESET' AND template_key = 'user.password_recovery')
        OR (purpose = 'EMAIL_VERIFICATION' AND template_key = 'user.email_verification'));
ALTER TABLE identity.delivery_intent ADD CONSTRAINT delivery_intent_link_expiry_check
    CHECK ((purpose IN ('FIRST_PASSWORD', 'ADMIN_RESET', 'PASSWORD_RESET', 'EMAIL_VERIFICATION'))
           = (expires_at IS NOT NULL));
ALTER TABLE identity.delivery_intent ADD CONSTRAINT delivery_intent_link_check
    CHECK ((purpose IN ('FIRST_PASSWORD', 'ADMIN_RESET', 'PASSWORD_RESET', 'EMAIL_VERIFICATION'))
           = (link_id IS NOT NULL));
