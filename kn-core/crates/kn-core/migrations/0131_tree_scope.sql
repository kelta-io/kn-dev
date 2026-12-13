-- Kn-dev spec p9/03 R13, R14: a collection's tree settings. A user collection is `node` (rows
-- belong to nodes) or `tenant` (shared, written at the root); a system collection is `root` (only a
-- root binding reaches it through the API). `tree_reads` is `down` or `down-and-up` on a `node`
-- collection and NULL otherwise. Every existing user collection becomes `node`/`down`; its table
-- gets `org_node_id` from `reconcile-collection-tables` (C10).
ALTER TABLE collection
    ADD COLUMN tree_scope text NOT NULL DEFAULT 'node'
        CONSTRAINT ck_collection_tree_scope CHECK (tree_scope IN ('node', 'tenant', 'root')),
    ADD COLUMN tree_reads text
        CONSTRAINT ck_collection_tree_reads CHECK (
            (tree_scope = 'node' AND tree_reads IN ('down', 'down-and-up'))
            OR (tree_scope <> 'node' AND tree_reads IS NULL)
        );

UPDATE collection SET tree_scope = 'root' WHERE system_collection IS TRUE;
UPDATE collection SET tree_reads = 'down' WHERE tree_scope = 'node';
