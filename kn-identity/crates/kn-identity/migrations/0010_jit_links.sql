-- Just-in-time provisioning (kn-dev spec p5/07 → The callback): a link written for the user core
-- created from a verified federated sign-in is made `via` `jit`. Nothing else changes.

ALTER TABLE identity.federated_identity DROP CONSTRAINT federated_identity_linked_via_check;
ALTER TABLE identity.federated_identity ADD CONSTRAINT federated_identity_linked_via_check CHECK (
    linked_via IN ('verified-email', 'confirm-password', 'jit'));
