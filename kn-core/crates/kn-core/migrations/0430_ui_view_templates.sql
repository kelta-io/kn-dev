-- Kelta Next core schema 0430 (kn-dev spec p8/33): `ui_view_template` is the `ui-view-templates`
-- collection: a composed screen to start a view or a record page from, as data.
CREATE TABLE ui_view_template (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100),
    label text NOT NULL,
    description text,
    kind text NOT NULL,
    definition jsonb NOT NULL,
    sort_order integer NOT NULL DEFAULT 0,
    active boolean NOT NULL DEFAULT true,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);
ALTER TABLE ui_view_template ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY ui_view_template FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON ui_view_template
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(),
                                        NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(),
                                             NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
