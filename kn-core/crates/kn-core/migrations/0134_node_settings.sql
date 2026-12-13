-- Kelta Next core schema 0134 (kn-dev spec p9/08): node settings and message sets.
--
-- `setting_value` gains the scope `org-node` (C1): a value per org node, inherited down the tree.
-- The root has none: its values are the tenant values, and its id is the tenant's (R2). A node
-- with values cannot be deleted (R4): the composite foreign key restricts, behind the `org-nodes`
-- delete guard that answers `409 IN_USE` first.
ALTER TABLE setting_value
    DROP CONSTRAINT setting_value_scope_check,
    DROP CONSTRAINT setting_value_one_per_scope,
    ADD COLUMN org_node_id uuid,
    ADD CONSTRAINT setting_value_scope_check CHECK (scope IN ('tenant', 'org-node', 'profile', 'user')),
    ADD CONSTRAINT setting_value_org_node_scope CHECK (
        (scope = 'org-node') = (org_node_id IS NOT NULL)
        AND org_node_id IS DISTINCT FROM tenant_id
    ),
    ADD CONSTRAINT setting_value_one_per_scope
        UNIQUE NULLS NOT DISTINCT (tenant_id, scope, profile_id, user_id, org_node_id, key),
    ADD CONSTRAINT setting_value_org_node_fkey
        FOREIGN KEY (tenant_id, org_node_id) REFERENCES org_node (tenant_id, id) ON DELETE RESTRICT;

CREATE INDEX setting_value_org_node_idx ON setting_value (tenant_id, org_node_id) WHERE org_node_id IS NOT NULL;

-- `ui_message` gains the message set (R11): null is the base catalog. The set joins the natural
-- key, so the index takes the name PostgreSQL would give `UNIQUE (tenant_id, key, locale,
-- message_set)`: core-query's unique-error mapper computes that name from the natural key and
-- answers a duplicate `409` by it. It keeps `lower(locale)`.
ALTER TABLE ui_message
    ADD COLUMN message_set text
        CONSTRAINT ui_message_message_set_check
        CHECK (message_set IS NULL OR (message_set ~ '^[a-z][a-z0-9-]*$' AND char_length(message_set) <= 100));

DROP INDEX ui_message_tenant_id_key_locale_key;
CREATE UNIQUE INDEX ui_message_tenant_id_key_locale_message_set_key
    ON ui_message (tenant_id, key, lower(locale), message_set) NULLS NOT DISTINCT;
