-- Kn-dev spec p9/13 R3 (G2): `ui-hierarchies` takes `treeScope: root-write` (kn-dev spec p9/05
-- R26), so every binding reads a tree's definition (a `kn.tree` at a node reads its hierarchy)
-- and only a root binding writes one. A hierarchy row holds collection and field names, never
-- record data.

-- The loader rewrites the packaged row too; this keeps the stored rows right from this step on.
UPDATE collection SET tree_scope = 'root-write' WHERE system_collection IS TRUE AND name = 'ui-hierarchies';

-- R26's DB check: the three restrictive write policies on the application role (a root binding
-- runs as `kn_org_root`, so they never bind the root). `ui_hierarchy` has no personal column,
-- so the rule is `false`: a binding below the root writes no row. Reads are not restricted.
CREATE POLICY org_root_write_insert ON ui_hierarchy AS RESTRICTIVE FOR INSERT TO SESSION_USER
    WITH CHECK (false);
CREATE POLICY org_root_write_update ON ui_hierarchy AS RESTRICTIVE FOR UPDATE TO SESSION_USER
    USING (false) WITH CHECK (false);
CREATE POLICY org_root_write_delete ON ui_hierarchy AS RESTRICTIVE FOR DELETE TO SESSION_USER
    USING (false);
