-- Portal sign-in (kn-dev spec p5/10 → Sign-in links): the claim link purposes `MAGIC_LINK` and
-- `PORTAL_INVITE`. Redeeming one starts a session and sets no password. A magic link remembers the
-- pending request that asked for it in 0011's `pending_key` and `binding_hash` (C7, D4), and the
-- other-browser confirmation (redeem step 4) stores its one-time value's SHA-256 for 300 s. A
-- sign-in link is a credential-class link under 0011's `claim_link_one_open`: a new one supersedes
-- an open invite or reset, and the other way round. The automatic invite's work check was created
-- unnamed in 0003: found by definition.

ALTER TABLE identity.claim_link DROP CONSTRAINT claim_link_purpose_check;
ALTER TABLE identity.claim_link ADD CONSTRAINT claim_link_purpose_check
    CHECK (purpose IN ('FIRST_PASSWORD', 'ADMIN_RESET', 'PASSWORD_RESET', 'EMAIL_VERIFICATION',
                       'MAGIC_LINK', 'PORTAL_INVITE'));
ALTER TABLE identity.claim_link DROP CONSTRAINT claim_link_revoke_reason_check;
ALTER TABLE identity.claim_link ADD CONSTRAINT claim_link_revoke_reason_check
    CHECK (revoke_reason IN ('superseded', 'user-changed', 'grant-holder', 'credential-reset', 'not-recoverable',
                             'ineligible'));

ALTER TABLE identity.claim_link
    ADD COLUMN confirm_hash bytea CHECK (confirm_hash IS NULL OR octet_length(confirm_hash) = 32),
    ADD COLUMN confirm_expires_at timestamptz;
ALTER TABLE identity.claim_link DROP CONSTRAINT claim_link_resume_columns;
ALTER TABLE identity.claim_link ADD CONSTRAINT claim_link_resume_columns CHECK (
    (pending_key IS NULL) = (binding_hash IS NULL)
    AND (purpose IN ('PASSWORD_RESET', 'MAGIC_LINK') OR pending_key IS NULL));
ALTER TABLE identity.claim_link ADD CONSTRAINT claim_link_confirm_columns CHECK (
    (confirm_hash IS NULL) = (confirm_expires_at IS NULL)
    AND (purpose IN ('MAGIC_LINK', 'PORTAL_INVITE') OR confirm_hash IS NULL));

-- The request's throttle (spec → The request, step 5) and the cleanup task (Retention).
CREATE INDEX claim_link_sign_in_created ON identity.claim_link (tenant_id, user_id, created_at)
    WHERE purpose = 'MAGIC_LINK';
CREATE INDEX claim_link_sign_in_spent ON identity.claim_link (tenant_id, updated_at)
    WHERE purpose IN ('MAGIC_LINK', 'PORTAL_INVITE');

DO $$
DECLARE c text;
BEGIN
    FOR c IN SELECT conname FROM pg_constraint
              WHERE conrelid = 'identity.delivery_intent'::regclass AND contype = 'c'
                AND pg_get_constraintdef(oid) LIKE '%work_id IS NULL%'
                AND pg_get_constraintdef(oid) LIKE '%FIRST_PASSWORD%'
    LOOP
        EXECUTE format('ALTER TABLE identity.delivery_intent DROP CONSTRAINT %I', c);
    END LOOP;
END
$$;

ALTER TABLE identity.delivery_intent DROP CONSTRAINT delivery_intent_purpose_check;
ALTER TABLE identity.delivery_intent ADD CONSTRAINT delivery_intent_purpose_check
    CHECK (purpose IN ('FIRST_PASSWORD', 'ADMIN_RESET', 'PASSWORD_CHANGED', 'ACCOUNT_LOCKED', 'ACCOUNT_UNLOCKED',
                       'PASSWORD_RESET', 'EMAIL_VERIFICATION', 'MAGIC_LINK', 'PORTAL_INVITE'));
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
        OR (purpose = 'PORTAL_INVITE' AND template_key = 'user.portal_invite'));
ALTER TABLE identity.delivery_intent DROP CONSTRAINT delivery_intent_link_expiry_check;
ALTER TABLE identity.delivery_intent ADD CONSTRAINT delivery_intent_link_expiry_check
    CHECK ((purpose IN ('FIRST_PASSWORD', 'ADMIN_RESET', 'PASSWORD_RESET', 'EMAIL_VERIFICATION',
                        'MAGIC_LINK', 'PORTAL_INVITE')) = (expires_at IS NOT NULL));
ALTER TABLE identity.delivery_intent DROP CONSTRAINT delivery_intent_link_check;
ALTER TABLE identity.delivery_intent ADD CONSTRAINT delivery_intent_link_check
    CHECK ((purpose IN ('FIRST_PASSWORD', 'ADMIN_RESET', 'PASSWORD_RESET', 'EMAIL_VERIFICATION',
                        'MAGIC_LINK', 'PORTAL_INVITE')) = (link_id IS NOT NULL));
-- The automatic invite on create (p2/17 R7) mails a portal user a portal invite.
ALTER TABLE identity.delivery_intent ADD CONSTRAINT delivery_intent_work_check
    CHECK (work_id IS NULL OR purpose IN ('FIRST_PASSWORD', 'PORTAL_INVITE'));
