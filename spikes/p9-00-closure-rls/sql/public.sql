-- Spike p9/00: the shared objects, as kn-core's migrations 0001 (tenant, kn_pinned_tenant) and
-- 0043 (kn_data.search_document) have them, plus the org tree (spec §2.1). Run as kn_platform.

CREATE TABLE tenant (
    id uuid PRIMARY KEY,
    slug text NOT NULL UNIQUE CHECK (char_length(slug) BETWEEN 1 AND 63),
    data_schema text NOT NULL UNIQUE CHECK (data_schema ~ '^[a-z_][a-z0-9_]{0,62}$'),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL
);
ALTER TABLE tenant ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY tenant FORCE ROW LEVEL SECURITY;

CREATE TABLE tenant_db_role (
    id uuid PRIMARY KEY,
    role_name text NOT NULL UNIQUE CHECK (char_length(role_name) BETWEEN 1 AND 63),
    pinned_tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    created_at timestamptz NOT NULL DEFAULT now()
);
ALTER TABLE tenant_db_role ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY tenant_db_role FORCE ROW LEVEL SECURITY;

CREATE FUNCTION kn_pinned_tenant() RETURNS uuid
    LANGUAGE sql STABLE SECURITY DEFINER
    SET search_path = pg_catalog, public
AS $$
    SELECT pinned_tenant_id FROM public.tenant_db_role WHERE role_name = session_user
$$;
REVOKE ALL ON FUNCTION kn_pinned_tenant() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION kn_pinned_tenant() TO PUBLIC;

CREATE POLICY tenant_isolation ON tenant FOR ALL
    USING (id = COALESCE((SELECT kn_pinned_tenant()),
                         NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (id = COALESCE((SELECT kn_pinned_tenant()),
                              NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

-- The tree (§2.1). Tenant-scoped, not tree-scoped: the reach policy reads them.
CREATE TABLE org_node (
    tenant_id  uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    id         uuid NOT NULL,
    parent_id  uuid,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, id),
    FOREIGN KEY (tenant_id, parent_id) REFERENCES org_node (tenant_id, id),
    CHECK ((parent_id IS NULL) = (id = tenant_id))
);
ALTER TABLE org_node ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY org_node FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON org_node FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE org_node_closure (
    tenant_id     uuid     NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    ancestor_id   uuid     NOT NULL,
    descendant_id uuid     NOT NULL,
    depth         smallint NOT NULL CHECK (depth >= 0),
    PRIMARY KEY (tenant_id, ancestor_id, descendant_id),
    FOREIGN KEY (tenant_id, ancestor_id) REFERENCES org_node (tenant_id, id),
    FOREIGN KEY (tenant_id, descendant_id) REFERENCES org_node (tenant_id, id)
);
CREATE INDEX ix_org_node_closure_descendant
    ON org_node_closure (tenant_id, descendant_id, depth);
ALTER TABLE org_node_closure ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY org_node_closure FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON org_node_closure FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

-- Search (0043), and its tree-scoped variant S2.
CREATE SCHEMA kn_data;
CREATE TABLE kn_data.search_document (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    collection_id uuid NOT NULL,
    record_id uuid NOT NULL,
    field_id uuid NOT NULL,
    config text NOT NULL,
    tsv tsvector NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, collection_id, record_id, field_id)
);
CREATE INDEX ix_search_document_field ON kn_data.search_document (tenant_id, field_id);
ALTER TABLE kn_data.search_document ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY kn_data.search_document FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON kn_data.search_document FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE kn_data.search_document_node (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    collection_id uuid NOT NULL,
    record_id uuid NOT NULL,
    field_id uuid NOT NULL,
    config text NOT NULL,
    tsv tsvector NOT NULL,
    org_node_id uuid NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, collection_id, record_id, field_id)
);
CREATE INDEX ix_search_document_node_field ON kn_data.search_document_node (tenant_id, field_id);
ALTER TABLE kn_data.search_document_node ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY kn_data.search_document_node FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON kn_data.search_document_node FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
