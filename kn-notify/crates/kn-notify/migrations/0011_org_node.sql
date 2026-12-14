-- Each message has a node (kn-dev spec p9/08 R19): the org node whose brand the mail was rendered
-- with and whose `notify.from.name` each delivery attempt reads (R18, R20). A public send stores
-- the caller's `nid`, a port call from kn-identity its input `orgNode`. NULL is the tenant's root,
-- as every message was before. Stored as given: no foreign key across services, and core answers
-- an unknown node as the root.
ALTER TABLE notify.email_message ADD COLUMN org_node_id uuid;
