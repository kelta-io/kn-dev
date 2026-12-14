-- Kn-dev spec p9/12 R50: kn-identity erases an anonymized user's credentials.
--
-- The grant reason `user-anonymized`: the user rule revokes every grant of a user core anonymized
-- with it (an inactive user's stays `user-inactive`). It keeps p9/09's `method-removed` (0023).
ALTER TABLE identity.grant DROP CONSTRAINT grant_revoke_reason_check;
ALTER TABLE identity.grant ADD CONSTRAINT grant_revoke_reason_check CHECK (
    revoke_reason IN ('sign-out', 'refresh-reuse', 'code-reuse', 'client-revoke', 'password-change',
                     'user-inactive', 'tenant-inactive', 'admin-reset', 'client-deleted', 'client-inactive',
                     'client-changed', 'admin-revoke', 'grant-limit', 'identity-unlinked', 'mfa-reset',
                     'consent-withdrawn', 'consent-missing', 'dpop-mismatch', 'user-revoke',
                     'signed-out-everywhere', 'device-code-reuse', 'client-not-allowed', 'resource-gone',
                     'assignment-removed', 'assignment-suspended', 'node-suspended', 'binding-missing',
                     'assignment-switch', 'method-removed', 'user-anonymized'));

-- A delivery work and its committed intent name each other, both `ON DELETE RESTRICT`, so neither
-- row could ever be deleted. The erasure deletes both in one transaction: the two references become
-- `NO ACTION DEFERRABLE INITIALLY IMMEDIATE`, checked at once as before everywhere else, and
-- deferred to the commit only by the erasure (`SET CONSTRAINTS … DEFERRED`).
ALTER TABLE identity.delivery_intent DROP CONSTRAINT delivery_intent_tenant_id_user_id_work_id_fkey;
ALTER TABLE identity.delivery_intent ADD CONSTRAINT delivery_intent_work_fkey
    FOREIGN KEY (tenant_id, user_id, work_id) REFERENCES identity.delivery_work (tenant_id, user_id, id)
    DEFERRABLE INITIALLY IMMEDIATE;
ALTER TABLE identity.delivery_work DROP CONSTRAINT delivery_work_tenant_id_user_id_intent_id_fkey;
ALTER TABLE identity.delivery_work ADD CONSTRAINT delivery_work_intent_fkey
    FOREIGN KEY (tenant_id, user_id, intent_id) REFERENCES identity.delivery_intent (tenant_id, user_id, id)
    DEFERRABLE INITIALLY IMMEDIATE;
