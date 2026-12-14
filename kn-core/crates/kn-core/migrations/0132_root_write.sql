-- Kn-dev spec p9/05 R25, R26: `treeScope: root-write`, a fourth tree value for a system
-- collection only. Every binding reads it under the profile's grants; only a root binding writes
-- its shared rows. `list-views` takes it: the provider's shared list views are read at every
-- node, and a node user keeps writing personal views through `/api/me/list-views`.
ALTER TABLE collection DROP CONSTRAINT ck_collection_tree_scope;
ALTER TABLE collection
    ADD CONSTRAINT ck_collection_tree_scope CHECK (tree_scope IN ('node', 'tenant', 'root', 'root-write'));

-- The loader rewrites the packaged row too; this keeps the stored rows right from this step on.
UPDATE collection SET tree_scope = 'root-write' WHERE system_collection IS TRUE AND name = 'list-views';

-- R26's DB check (design call 3, defence in depth): a `root-write` table carries no
-- `org_node_id` and no reach policy. Instead three restrictive policies on the application role
-- (a root binding runs as `kn_org_root`, kn-dev spec p9/03 R3, so they never bind the root)
-- admit a binding below the root only to the collection's personal rows. Reads are not
-- restricted. kn-db's `check_catalog` convention 8 accepts a table as `root-write` only with
-- these three.
CREATE POLICY org_root_write_insert ON list_view AS RESTRICTIVE FOR INSERT TO SESSION_USER
    WITH CHECK (owner_id IS NOT NULL);
CREATE POLICY org_root_write_update ON list_view AS RESTRICTIVE FOR UPDATE TO SESSION_USER
    USING (owner_id IS NOT NULL) WITH CHECK (owner_id IS NOT NULL);
CREATE POLICY org_root_write_delete ON list_view AS RESTRICTIVE FOR DELETE TO SESSION_USER
    USING (owner_id IS NOT NULL);
