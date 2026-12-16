-- Kelta Next core schema 0230 (kn-dev spec p2/47): `seal_rule` is the `seal-rules` collection.
-- A rule belongs to its collection's definition and is deleted with it: through the pipeline, for
-- its version and events, with the foreign key as the backstop.
CREATE TABLE seal_rule (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    collection_id uuid NOT NULL,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100),
    description text,
    active boolean NOT NULL DEFAULT true,
    condition text NOT NULL,
    operations jsonb NOT NULL DEFAULT '["update","delete"]'::jsonb,
    allowed_fields jsonb NOT NULL DEFAULT '[]'::jsonb,
    override_by text,
    error_message text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, collection_id, name),
    FOREIGN KEY (tenant_id, collection_id) REFERENCES collection (tenant_id, id) ON DELETE CASCADE
);
ALTER TABLE seal_rule ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY seal_rule FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON seal_rule FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
