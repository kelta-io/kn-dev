-- Headless portal and self-signup (kn-dev spec p5/11 → Sign-in links): the claim link purpose
-- `PORTAL_SIGNUP` (credential class, like 0012's sign-in links) and the headless request stored on
-- a link-code. A link with a headless request is redeemed only at the token endpoint, by the
-- client, redirect URI and PKCE verifier it names; only `MAGIC_LINK` and `PORTAL_SIGNUP` may carry
-- one, and `PORTAL_SIGNUP` always does.

ALTER TABLE identity.claim_link DROP CONSTRAINT claim_link_purpose_check;
ALTER TABLE identity.claim_link ADD CONSTRAINT claim_link_purpose_check
    CHECK (purpose IN ('FIRST_PASSWORD', 'ADMIN_RESET', 'PASSWORD_RESET', 'EMAIL_VERIFICATION',
                       'MAGIC_LINK', 'PORTAL_INVITE', 'PORTAL_SIGNUP'));

ALTER TABLE identity.claim_link
    ADD COLUMN client_id text CHECK (client_id IS NULL OR client_id ~ '^kca_[0-9a-hjkmnp-tv-z]{26}$'),
    ADD COLUMN redirect_uri text CHECK (redirect_uri IS NULL OR octet_length(redirect_uri) <= 2000),
    ADD COLUMN scope text[],
    ADD COLUMN state text CHECK (state IS NULL OR octet_length(state) <= 4096),
    ADD COLUMN nonce text CHECK (nonce IS NULL OR octet_length(nonce) <= 4096),
    ADD COLUMN code_challenge text CHECK (code_challenge IS NULL OR code_challenge ~ '^[A-Za-z0-9_-]{43}$');
-- All set or all null (`state` and `nonce` are optional parts of a set request); only the two
-- sign-in purposes carry one, and a signup link always does.
ALTER TABLE identity.claim_link ADD CONSTRAINT claim_link_headless_columns CHECK (
    (client_id IS NULL) = (redirect_uri IS NULL)
    AND (client_id IS NULL) = (scope IS NULL)
    AND (client_id IS NULL) = (code_challenge IS NULL)
    AND (client_id IS NOT NULL OR (state IS NULL AND nonce IS NULL))
    AND (purpose IN ('MAGIC_LINK', 'PORTAL_SIGNUP') OR client_id IS NULL)
    AND (purpose <> 'PORTAL_SIGNUP' OR client_id IS NOT NULL));

-- Signup's throttles (spec → Self-signup, steps 6 and 8): per address and per tenant.
CREATE INDEX claim_link_signup_created ON identity.claim_link (tenant_id, created_at)
    WHERE purpose = 'PORTAL_SIGNUP';
CREATE INDEX claim_link_signup_login ON identity.claim_link (tenant_id, login, created_at)
    WHERE purpose = 'PORTAL_SIGNUP';
-- Turning `signInLinks` or `selfSignup` off revokes the app's open link-codes (C10's reconcile).
CREATE INDEX claim_link_open_by_client ON identity.claim_link (tenant_id, client_id)
    WHERE client_id IS NOT NULL AND redeemed_at IS NULL AND revoked_at IS NULL;
-- The cleanup task deletes ended signup links with the sign-in links.
DROP INDEX identity.claim_link_sign_in_spent;
CREATE INDEX claim_link_sign_in_spent ON identity.claim_link (tenant_id, updated_at)
    WHERE purpose IN ('MAGIC_LINK', 'PORTAL_INVITE', 'PORTAL_SIGNUP');

ALTER TABLE identity.delivery_intent DROP CONSTRAINT delivery_intent_purpose_check;
ALTER TABLE identity.delivery_intent ADD CONSTRAINT delivery_intent_purpose_check
    CHECK (purpose IN ('FIRST_PASSWORD', 'ADMIN_RESET', 'PASSWORD_CHANGED', 'ACCOUNT_LOCKED', 'ACCOUNT_UNLOCKED',
                       'PASSWORD_RESET', 'EMAIL_VERIFICATION', 'MAGIC_LINK', 'PORTAL_INVITE', 'MFA_ENROLLED', 'MFA_RESET',
                       'MFA_LOCKED', 'PORTAL_SIGNUP'));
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
        OR (purpose = 'MFA_LOCKED' AND template_key = 'user.mfa_locked')
        OR (purpose = 'PORTAL_SIGNUP' AND template_key = 'user.portal_signup'));
ALTER TABLE identity.delivery_intent DROP CONSTRAINT delivery_intent_link_expiry_check;
ALTER TABLE identity.delivery_intent ADD CONSTRAINT delivery_intent_link_expiry_check
    CHECK ((purpose IN ('FIRST_PASSWORD', 'ADMIN_RESET', 'PASSWORD_RESET', 'EMAIL_VERIFICATION',
                        'MAGIC_LINK', 'PORTAL_INVITE', 'PORTAL_SIGNUP')) = (expires_at IS NOT NULL));
ALTER TABLE identity.delivery_intent DROP CONSTRAINT delivery_intent_link_check;
ALTER TABLE identity.delivery_intent ADD CONSTRAINT delivery_intent_link_check
    CHECK ((purpose IN ('FIRST_PASSWORD', 'ADMIN_RESET', 'PASSWORD_RESET', 'EMAIL_VERIFICATION',
                        'MAGIC_LINK', 'PORTAL_INVITE', 'PORTAL_SIGNUP')) = (link_id IS NOT NULL));
