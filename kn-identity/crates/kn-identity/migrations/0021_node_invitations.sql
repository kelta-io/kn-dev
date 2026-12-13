-- Kn-dev spec p9/07 R22: an invitation to an org node is delivered through spec p2/17's automatic
-- path with the origin NODE_INVITATION. Its receipt is core's org_node_invitation row, one per
-- invitation, so two invitations of one user at one generation are two pieces of work: the
-- one-work-per-generation key holds only for the creation origins. The linkless notice
-- ACCESS_GRANTED tells a user who can already sign in that it has access to the node.

ALTER TABLE identity.delivery_work DROP CONSTRAINT delivery_work_origin_check;
ALTER TABLE identity.delivery_work ADD CONSTRAINT delivery_work_origin_check
    CHECK (origin IN ('RUNTIME_USER', 'RUNTIME_FIRST_ADMIN', 'NODE_INVITATION'));
ALTER TABLE identity.delivery_work DROP CONSTRAINT delivery_work_tenant_id_user_id_expected_generation_key;
CREATE UNIQUE INDEX delivery_work_creation_generation ON identity.delivery_work (tenant_id, user_id, expected_generation)
    WHERE origin <> 'NODE_INVITATION';

ALTER TABLE identity.delivery_intent DROP CONSTRAINT delivery_intent_purpose_check;
ALTER TABLE identity.delivery_intent ADD CONSTRAINT delivery_intent_purpose_check
    CHECK (purpose IN ('FIRST_PASSWORD', 'ADMIN_RESET', 'PASSWORD_CHANGED', 'ACCOUNT_LOCKED', 'ACCOUNT_UNLOCKED',
                       'PASSWORD_RESET', 'EMAIL_VERIFICATION', 'MAGIC_LINK', 'PORTAL_INVITE', 'MFA_ENROLLED', 'MFA_RESET',
                       'MFA_LOCKED', 'PORTAL_SIGNUP', 'ACCESS_GRANTED'));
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
        OR (purpose = 'ACCESS_GRANTED' AND template_key = 'user.access_granted'));
ALTER TABLE identity.delivery_intent DROP CONSTRAINT delivery_intent_work_check;
ALTER TABLE identity.delivery_intent ADD CONSTRAINT delivery_intent_work_check
    CHECK (work_id IS NULL OR purpose IN ('FIRST_PASSWORD', 'PORTAL_INVITE', 'ACCESS_GRANTED'));
