-- One clean-up deletes every kind of ended link (src/link_cleanup.rs), oldest first.
DROP INDEX identity.claim_link_recovery_spent;
DROP INDEX identity.claim_link_sign_in_spent;
CREATE INDEX claim_link_ended ON identity.claim_link (tenant_id, updated_at);
