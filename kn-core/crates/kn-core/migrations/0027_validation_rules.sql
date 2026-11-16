-- Kelta Next core schema 0027 (spec p2/26): `validation_rule` is the `validation-rules` collection.
-- A rule belongs to its collection's definition and is deleted with it: through the pipeline, for
-- its version and events, with the foreign key as the backstop.
CREATE TABLE validation_rule (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    collection_id uuid NOT NULL,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100),
    description text,
    active boolean NOT NULL DEFAULT true,
    error_condition_formula text NOT NULL,
    error_message text NOT NULL,
    error_field text,
    evaluate_on text NOT NULL DEFAULT 'CREATE_AND_UPDATE',
    severity text NOT NULL DEFAULT 'ERROR',
    enforce_on_client boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, collection_id, name),
    FOREIGN KEY (tenant_id, collection_id) REFERENCES collection (tenant_id, id) ON DELETE CASCADE
);
ALTER TABLE validation_rule ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY validation_rule FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON validation_rule FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
