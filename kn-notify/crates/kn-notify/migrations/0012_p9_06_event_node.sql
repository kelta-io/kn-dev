-- Kn-dev spec p9/06 R36, R37: kn-notify's outbox names each event's org node.
--
-- Every tenant row of the queue tables stores the org node its event is about (kn-outbox
-- `sql/outbox.sql`): the envelope's `orgNodeId`, which the relay publishes as `X-Org-Node-Id`. It is
-- the last column, as kn-outbox's DDL has it. Nothing is in production, so a row already queued
-- names its tenant's root, whose id is the tenant's (R37). No reference: an event may outlive its
-- node (R39). Version 12: p9/08's `0011_org_node.sql` is 11.

ALTER TABLE notify.outbox ADD COLUMN org_node_id uuid;
UPDATE notify.outbox SET org_node_id = tenant_id;
ALTER TABLE notify.outbox ALTER COLUMN org_node_id SET NOT NULL;

ALTER TABLE notify.outbox_dead ADD COLUMN org_node_id uuid;
UPDATE notify.outbox_dead SET org_node_id = tenant_id;
ALTER TABLE notify.outbox_dead ALTER COLUMN org_node_id SET NOT NULL;
