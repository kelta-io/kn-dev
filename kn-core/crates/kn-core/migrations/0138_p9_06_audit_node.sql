-- Kn-dev spec p9/06 R56: every audit event names the actor's node and assignment.
--
-- `actor_org_node_id` is the node the actor acted at: a user's bound node, the tenant's root (its
-- id, spec p9/01 C2) for every other actor and for system work. Rows stored before this migration
-- were all written at the root, so the backfill is the root. `actor_org_assignment_id` is the
-- assignment a user acted through; NULL for system work and every other actor. Neither has a
-- foreign key: the log keeps naming a node or an assignment after it is deleted.
ALTER TABLE audit_event ADD COLUMN actor_org_node_id uuid;
UPDATE audit_event SET actor_org_node_id = tenant_id;
ALTER TABLE audit_event ALTER COLUMN actor_org_node_id SET NOT NULL;
ALTER TABLE audit_event ADD COLUMN actor_org_assignment_id uuid;

-- `filter[actorOrgNode][eq]=` on `audit-events` (R56), newest first like the log's own index.
CREATE INDEX audit_event_tenant_actor_node ON audit_event (tenant_id, actor_org_node_id, occurred_at DESC, id DESC);
