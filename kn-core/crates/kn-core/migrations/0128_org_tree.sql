-- Kelta Next core schema 0128 (kn-dev spec p9/01, the org tree model): a tenant's org tree.
--
-- `org_node_type` is the `org-node-types` config type: a type's name, and the types a node of it
-- may sit under (`allowed_parents`, kn-protocol org-node-type-parents.v1, checked by the
-- pipeline). Core's package seeds `root`.
--
-- `org_node` is the `org-nodes` data collection. The root's id is the tenant's id and it is the
-- only node with no parent and the only node of type `root` (the two CHECKs, spec R1, R6, C2).
-- Every other node has a parent in the same tenant (the composite foreign key), and a type that
-- exists in the tenant (the foreign key on `(tenant_id, node_type)`, spec R3), so a writer that
-- skips the pipeline's hooks still cannot leave a node with a type that does not exist. A node has
-- no stored depth (C13): its depth is its closure row from the root.
--
-- `org_node_closure` is the transitive closure of `parent_id`, depths included: one row per
-- (ancestor, descendant) pair, `(n, n, 0)` for every node. It is written only by core-org-tree,
-- in the node write's own transaction under the tenant's tree lock (kn-db `lock_org_tree`). Its
-- primary key serves "the subtree of a node" (a prefix scan after `tenant_id`), the descendant
-- index "the ancestors of a node". It has no `created_at`: a move deletes and rewrites rows, so
-- a row's creation time means nothing (spec p9/00 measured the table without one).
--
-- All three are tenant-scoped with the one `tenant_isolation` policy, in spec p9/01 C6's form.

CREATE TABLE org_node_type (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (name ~ '^[a-z][a-z0-9-]{0,62}$'),
    display_name text NOT NULL CHECK (char_length(display_name) BETWEEN 1 AND 100),
    description text CHECK (char_length(description) <= 500),
    allowed_parents jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);

CREATE TABLE org_node (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    parent_id uuid,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 200),
    description text CHECK (char_length(description) <= 500),
    node_type text NOT NULL,
    status text NOT NULL DEFAULT 'ACTIVE' CHECK (status IN ('ACTIVE', 'SUSPENDED')),
    external_key text CHECK (char_length(external_key) BETWEEN 1 AND 200),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, parent_id) REFERENCES org_node (tenant_id, id),
    FOREIGN KEY (tenant_id, node_type) REFERENCES org_node_type (tenant_id, name),
    CONSTRAINT org_node_root_has_no_parent CHECK ((parent_id IS NULL) = (id = tenant_id)),
    CONSTRAINT org_node_only_root_is_root CHECK ((id = tenant_id) = (node_type = 'root'))
);
CREATE INDEX org_node_created ON org_node (tenant_id, created_at DESC, id DESC);
CREATE INDEX ix_org_node_parent ON org_node (tenant_id, parent_id);
-- The `externalKey` unique field (C12): named as the query engine maps a unique violation back to
-- its field (`<table>_tenant_id_<column>_key`); a node without one is not constrained.
CREATE UNIQUE INDEX org_node_tenant_id_external_key_key ON org_node (tenant_id, external_key)
    WHERE external_key IS NOT NULL;

CREATE TABLE org_node_closure (
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    ancestor_id uuid NOT NULL,
    descendant_id uuid NOT NULL,
    depth smallint NOT NULL CHECK (depth >= 0),
    PRIMARY KEY (tenant_id, ancestor_id, descendant_id),
    FOREIGN KEY (tenant_id, ancestor_id) REFERENCES org_node (tenant_id, id),
    FOREIGN KEY (tenant_id, descendant_id) REFERENCES org_node (tenant_id, id)
);
CREATE INDEX ix_org_node_closure_descendant ON org_node_closure (tenant_id, descendant_id, depth);

ALTER TABLE org_node_type ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY org_node_type FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON org_node_type FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

ALTER TABLE org_node ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY org_node FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON org_node FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

ALTER TABLE org_node_closure ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY org_node_closure FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON org_node_closure FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
