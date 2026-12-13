-- Kn-dev spec p9/06 R36, R37: kn-identity's outbox and its audit queue name each event's org node.
--
-- Every tenant row of the queue tables stores the org node its event is about (kn-outbox
-- `sql/outbox.sql`): the envelope's `orgNodeId`, which the relay publishes as `X-Org-Node-Id`. It is
-- the last column, as kn-outbox's DDL has it. Nothing is in production, so a row already queued
-- names its tenant's root, whose id is the tenant's (R37). No reference: an event may outlive its
-- node (R39).

ALTER TABLE identity.outbox ADD COLUMN org_node_id uuid;
UPDATE identity.outbox SET org_node_id = tenant_id;
ALTER TABLE identity.outbox ALTER COLUMN org_node_id SET NOT NULL;

ALTER TABLE identity.outbox_dead ADD COLUMN org_node_id uuid;
UPDATE identity.outbox_dead SET org_node_id = tenant_id;
ALTER TABLE identity.outbox_dead ALTER COLUMN org_node_id SET NOT NULL;

ALTER TABLE identity_audit_queue.outbox ADD COLUMN org_node_id uuid;
UPDATE identity_audit_queue.outbox SET org_node_id = tenant_id;
ALTER TABLE identity_audit_queue.outbox ALTER COLUMN org_node_id SET NOT NULL;

ALTER TABLE identity_audit_queue.outbox_dead ADD COLUMN org_node_id uuid;
UPDATE identity_audit_queue.outbox_dead SET org_node_id = tenant_id;
ALTER TABLE identity_audit_queue.outbox_dead ALTER COLUMN org_node_id SET NOT NULL;
