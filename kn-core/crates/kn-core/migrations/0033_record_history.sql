-- Kelta Next core schema 0027 (spec p2/30): `data_record_version` is record history of user
-- collections, written in the record's transaction. It has no foreign key to `collection`: this
-- table moves to the data side with p8/01, so collection delete removes its rows explicitly.
-- Snapshots and changed fields are keyed by field UUID (`<parent id>#<suffix>` for a companion).
CREATE TABLE data_record_version (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    collection_id uuid NOT NULL,
    record_id uuid NOT NULL,
    version_number integer NOT NULL CHECK (version_number > 0),
    change_type text NOT NULL CHECK (change_type IN ('CREATED', 'UPDATED', 'DELETED')),
    change_source text NOT NULL CHECK (change_source IN ('API', 'WORKFLOW', 'SYSTEM', 'IMPORT')),
    changed_by uuid,
    changed_fields jsonb NOT NULL,
    snapshot jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, collection_id, record_id, version_number)
);
CREATE INDEX data_record_version_by_time ON data_record_version (tenant_id, collection_id, created_at DESC);
ALTER TABLE data_record_version ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY data_record_version FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON data_record_version FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

-- The `field-types` fact history reads: stored rollups are not `computed`.
ALTER TABLE field_type ADD COLUMN platform_derived boolean NOT NULL DEFAULT false;

-- `activity-sources`: the read-only rows behind the record timeline, written only by packages.
CREATE TABLE activity_source (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100),
    "order" integer NOT NULL DEFAULT 0,
    kind text NOT NULL CHECK (kind IN ('versions', 'entries')),
    path text NOT NULL,
    params jsonb,
    time_field text,
    actor_field text,
    title_field text,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);
ALTER TABLE activity_source ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY activity_source FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON activity_source FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
