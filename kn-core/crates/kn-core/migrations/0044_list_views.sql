-- Kelta Next core schema 0044 (spec p2/28): `list_view` is the `list-views` collection. A row with an
-- owner is one user's saved view (p2/22 → Personal rows); without one it is a shared view. A view
-- belongs to its collection and is deleted with it: through the pipeline for shared rows, with the
-- foreign key as the backstop, which also removes personal rows. The partial index backs the
-- hook's `DEFAULT_VIEW_EXISTS`: one default per collection and owner.
CREATE TABLE list_view (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    collection_id uuid NOT NULL,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100),
    display_name text NOT NULL,
    is_default boolean NOT NULL DEFAULT false,
    columns jsonb NOT NULL,
    filters jsonb NOT NULL DEFAULT '[]',
    sort jsonb NOT NULL DEFAULT '[]',
    page_size integer,
    group_by text,
    -- No CHECK: the client trusts no row, so a value changed by SQL falls back to the table.
    mode text NOT NULL DEFAULT 'table',
    mode_config jsonb,
    owner_id uuid,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE NULLS NOT DISTINCT (tenant_id, collection_id, owner_id, name),
    FOREIGN KEY (tenant_id, collection_id) REFERENCES collection (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, owner_id) REFERENCES platform_user (tenant_id, id) ON DELETE CASCADE
);
CREATE UNIQUE INDEX list_view_one_default ON list_view (tenant_id, collection_id, owner_id)
    NULLS NOT DISTINCT WHERE is_default;
CREATE INDEX list_view_owner ON list_view (tenant_id, owner_id, collection_id) WHERE owner_id IS NOT NULL;
ALTER TABLE list_view ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY list_view FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON list_view FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
