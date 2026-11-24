-- Kelta Next core schema 0110 (kn-dev spec p6/12 C3, C9): the two documents config types.
-- `document_template` is one PDF layout of one data collection: its page setup and its block
-- tree (kn-protocol document-template.v1) as JSON, checked at save by core-documents' validator.
-- `document_asset` is one PNG or JPEG image a template shows by key, as standard base64.

CREATE TABLE document_template (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    key text NOT NULL CHECK (char_length(key) <= 127 AND key ~ '^[a-z][a-z0-9-]{0,62}(\.[a-z][a-z0-9-]{0,62})?$'),
    label text NOT NULL CHECK (char_length(label) BETWEEN 1 AND 100),
    description text CHECK (char_length(description) <= 500),
    collection text NOT NULL CHECK (char_length(collection) <= 63),
    active boolean NOT NULL DEFAULT false,
    permission text CHECK (char_length(permission) <= 100),
    file_name jsonb CHECK (file_name IS NULL OR jsonb_typeof(file_name) = 'array'),
    locale jsonb CHECK (locale IS NULL OR jsonb_typeof(locale) = 'object'),
    time_zone jsonb CHECK (time_zone IS NULL OR jsonb_typeof(time_zone) = 'object'),
    theme text CHECK (char_length(theme) <= 100),
    page jsonb CHECK (page IS NULL OR jsonb_typeof(page) = 'object'),
    style jsonb CHECK (style IS NULL OR jsonb_typeof(style) = 'object'),
    header jsonb CHECK (header IS NULL OR jsonb_typeof(header) = 'array'),
    footer jsonb CHECK (footer IS NULL OR jsonb_typeof(footer) = 'array'),
    first_page jsonb CHECK (first_page IS NULL OR jsonb_typeof(first_page) = 'object'),
    body jsonb NOT NULL CHECK (jsonb_typeof(body) = 'array'),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, key)
);
-- The template options of a record page: a collection's templates (Routes, template options).
CREATE INDEX document_template_collection ON document_template (tenant_id, collection, key);
ALTER TABLE document_template ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY document_template FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON document_template FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE document_asset (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    key text NOT NULL CHECK (char_length(key) <= 127 AND key ~ '^[a-z][a-z0-9-]{0,62}(\.[a-z][a-z0-9-]{0,62})?$'),
    label text NOT NULL CHECK (char_length(label) BETWEEN 1 AND 100),
    media_type text NOT NULL CHECK (media_type IN ('image/png', 'image/jpeg')),
    -- Standard base64; at most documents.assets.max-bytes decoded (its cap, 2 MiB, here).
    content text NOT NULL CHECK (octet_length(content) BETWEEN 4 AND 2796204),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, key)
);
ALTER TABLE document_asset ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY document_asset FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON document_asset FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
