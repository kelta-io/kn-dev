-- Kn-dev spec p9/07 R22, R23: an invitation to a node is its own delivery receipt, and invitations
-- are kept 30 days.
--
-- R22: kn-identity's automatic delivery verifies the invitation against core's internal read
-- (`GET /internal/tenants/{tenantId}/org-node-invitations/{id}`), so the row stores the user's
-- spec p2/17 subject generation when the invitation committed and the inviter's verified
-- credential (`{"credentialKind": "OIDC" | "PAT", ...}`). A row written before this step has
-- neither and was never delivered: nothing in production holds one (no expand/contract before
-- production), so they are removed rather than given a value no receipt could prove.
DELETE FROM org_node_invitation;
ALTER TABLE org_node_invitation
    ADD COLUMN subject_generation text NOT NULL CHECK (subject_generation ~ '^[A-Za-z0-9_-]{130}$'),
    ADD COLUMN initiator jsonb NOT NULL;

-- R23: the retention job (`core.org-node-invitations.retention`) walks one tenant's rows by
-- `created_at`, then `id`, in bounded keyset batches.
DROP INDEX ix_org_node_invitation_created;
CREATE INDEX org_node_invitation_created ON org_node_invitation (tenant_id, created_at, id);
