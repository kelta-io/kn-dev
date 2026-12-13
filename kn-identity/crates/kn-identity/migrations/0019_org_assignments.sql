-- Kelta Next identity schema 0019 (kn-dev spec p9/02 C4, C8): every grant is bound to one org
-- assignment. `org_assignment_id`, `org_node_id` and `bound_at` say which and since when (no
-- foreign key across services); a grant token can be revoked on its own (`revoked_at`,
-- `revoke_reason`: a switch ends the old access tokens and keeps the grant, R21).

-- C8: the grant reasons (and `assignment-switch` for the delegated grants a switch's token
-- revocation cascades to, spec p5/01 C16).
ALTER TABLE identity.grant DROP CONSTRAINT grant_revoke_reason_check;
ALTER TABLE identity.grant ADD CONSTRAINT grant_revoke_reason_check CHECK (
    revoke_reason IN ('sign-out', 'refresh-reuse', 'code-reuse', 'client-revoke', 'password-change',
                     'user-inactive', 'tenant-inactive', 'admin-reset', 'client-deleted', 'client-inactive',
                     'client-changed', 'admin-revoke', 'grant-limit', 'identity-unlinked', 'mfa-reset',
                     'consent-withdrawn', 'consent-missing', 'dpop-mismatch', 'user-revoke',
                     'signed-out-everywhere', 'device-code-reuse', 'client-not-allowed', 'resource-gone',
                     'assignment-removed', 'assignment-suspended', 'node-suspended', 'binding-missing',
                     'assignment-switch'));

ALTER TABLE identity.grant
    ADD COLUMN org_assignment_id uuid,
    ADD COLUMN org_node_id uuid,
    ADD COLUMN bound_at timestamptz,
    -- R20, R33: the `auth-methods` row that signed the grant's session in, when it was not the
    -- password method (a federated or magic-link sign-in); a switch judges its target on it.
    ADD COLUMN sign_in_method text;

-- C4, N7: no grant made before this migration has a binding, and its access tokens carry no
-- `org_node` (the edge refuses them, R25). Every live one ends here; nothing is in production.
UPDATE identity.grant SET revoked_at = now(), revoke_reason = 'binding-missing', updated_at = now()
WHERE revoked_at IS NULL;

-- The ended rows keep their history: the nil assignment (which names no assignment, so no
-- selector ever matches it on a live grant) at the tenant's root, bound when they were made.
UPDATE identity.grant
SET org_assignment_id = '00000000-0000-0000-0000-000000000000', org_node_id = tenant_id, bound_at = created_at
WHERE org_assignment_id IS NULL;

ALTER TABLE identity.grant
    ALTER COLUMN org_assignment_id SET NOT NULL,
    ALTER COLUMN org_node_id SET NOT NULL,
    ALTER COLUMN bound_at SET NOT NULL,
    ALTER COLUMN bound_at SET DEFAULT now(),
    -- A live grant always names a real assignment.
    ADD CONSTRAINT grant_live_binding CHECK (
        revoked_at IS NOT NULL OR org_assignment_id <> '00000000-0000-0000-0000-000000000000');

-- R29, R30: the user rule selects one user's grants by assignment, the node rule by node.
CREATE INDEX grant_assignment_open ON identity.grant (tenant_id, org_assignment_id) WHERE revoked_at IS NULL;
CREATE INDEX grant_node_open ON identity.grant (tenant_id, org_node_id) WHERE revoked_at IS NULL;

-- R21, C4: a revoke by token.
ALTER TABLE identity.grant_token
    ADD COLUMN revoked_at timestamptz,
    ADD COLUMN revoke_reason text CHECK (revoke_reason IN ('assignment-switch')),
    ADD CONSTRAINT grant_token_revoked_reason CHECK ((revoked_at IS NULL) = (revoke_reason IS NULL));
