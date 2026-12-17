-- Kn-dev spec p10/14 R52: the linkless notice to the target of a staff impersonation. It is one
-- more closed purpose of spec p2/17's delivery intents, its template `user.impersonation_notice`.
ALTER TABLE identity.delivery_intent DROP CONSTRAINT delivery_intent_purpose_check;
ALTER TABLE identity.delivery_intent ADD CONSTRAINT delivery_intent_purpose_check
    CHECK (purpose IN ('FIRST_PASSWORD', 'ADMIN_RESET', 'PASSWORD_CHANGED', 'ACCOUNT_LOCKED', 'ACCOUNT_UNLOCKED',
                       'PASSWORD_RESET', 'EMAIL_VERIFICATION', 'MAGIC_LINK', 'PORTAL_INVITE', 'MFA_ENROLLED', 'MFA_RESET',
                       'MFA_LOCKED', 'PORTAL_SIGNUP', 'ACCESS_GRANTED', 'IMPERSONATION_NOTICE'));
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
        OR (purpose = 'PORTAL_SIGNUP' AND template_key = 'user.portal_signup')
        OR (purpose = 'ACCESS_GRANTED' AND template_key = 'user.access_granted')
        OR (purpose = 'IMPERSONATION_NOTICE' AND template_key = 'user.impersonation_notice'));
