-- Kelta Next identity schema 0023 (kn-dev spec p9/09).
--
-- R34: a grant records the sign-in method by id and node (`sign_in_method_id`,
-- `sign_in_method_node`: the tenant's id for a tenant-wide method) beside its name. A method
-- re-created under the same name is never the recorded one. Deleting a node-bound method revokes
-- its grants with `method-removed`.
ALTER TABLE identity.grant
    ADD COLUMN sign_in_method_id uuid,
    ADD COLUMN sign_in_method_node uuid;

-- Every method before this slice is tenant-wide: each live grant gets its method's id by name, or
-- the password method's (the first enabled-or-not `password` row whose `user_types` holds
-- `INTERNAL`, by position then name, as the sign-in data lists it) when it recorded no name. A
-- grant whose method is gone keeps no id and allows nothing at a switch.
UPDATE identity.grant g
SET sign_in_method_id = m.id, sign_in_method_node = g.tenant_id
FROM public.auth_method m
WHERE g.revoked_at IS NULL AND g.sign_in_method IS NOT NULL
  AND m.tenant_id = g.tenant_id AND m.name = g.sign_in_method;

UPDATE identity.grant g
SET sign_in_method_id = (
        SELECT m.id FROM public.auth_method m
        WHERE m.tenant_id = g.tenant_id AND m.kind = 'password' AND m.user_types ? 'INTERNAL'
        ORDER BY m.position, m.name LIMIT 1),
    sign_in_method_node = g.tenant_id
WHERE g.revoked_at IS NULL AND g.sign_in_method IS NULL;

CREATE INDEX grant_method_open ON identity.grant (tenant_id, sign_in_method_id) WHERE revoked_at IS NULL;

ALTER TABLE identity.grant DROP CONSTRAINT grant_revoke_reason_check;
ALTER TABLE identity.grant ADD CONSTRAINT grant_revoke_reason_check CHECK (
    revoke_reason IN ('sign-out', 'refresh-reuse', 'code-reuse', 'client-revoke', 'password-change',
                     'user-inactive', 'tenant-inactive', 'admin-reset', 'client-deleted', 'client-inactive',
                     'client-changed', 'admin-revoke', 'grant-limit', 'identity-unlinked', 'mfa-reset',
                     'consent-withdrawn', 'consent-missing', 'dpop-mismatch', 'user-revoke',
                     'signed-out-everywhere', 'device-code-reuse', 'client-not-allowed', 'resource-gone',
                     'assignment-removed', 'assignment-suspended', 'node-suspended', 'binding-missing',
                     'assignment-switch', 'method-removed'));

-- R35: a link carries its provider's node when it was made (null: a tenant-wide provider). Every
-- link before this slice is tenant-wide.
ALTER TABLE identity.federated_identity ADD COLUMN org_node_id uuid;

-- R29: the history depth the person's non-root assignments asked at their last set (null: none
-- deeper than the tenant's). The tenant's history prune keeps the deeper of this and the tenant's
-- depth: kn-identity reads no node setting value (kn-dev spec p9/08 R21).
ALTER TABLE identity.password_credential
    ADD COLUMN node_history_depth smallint CHECK (node_history_depth >= 0);
