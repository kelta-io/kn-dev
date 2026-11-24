-- Kelta Next core schema 0111 (kn-dev spec p6/12 C15, C16, C22–C24, C27, Generate step 8):
-- generated documents. `document` is one issued PDF of one record (no collection maps it: the
-- documents routes serve it, C22); `document_content` its PDF and `document_page` its viewer
-- images, inserted in the document's transaction and never updated; `document_field` and
-- `document_record` the fields and records it used, which every read checks (C24);
-- `document_view` the reader's `document.viewed` window (C27); `document_attempt` the generation
-- rates (Generate step 8); `document_usage` the tenant's stored bytes (C23).

CREATE TABLE document (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (char_length(name) BETWEEN 5 AND 204),
    template text NOT NULL,
    template_version integer NOT NULL CHECK (template_version >= 1),
    collection text NOT NULL,
    record uuid NOT NULL,
    locale text NOT NULL,
    time_zone text NOT NULL,
    page_count integer NOT NULL CHECK (page_count >= 1),
    byte_size bigint NOT NULL CHECK (byte_size >= 1),
    sha256 text NOT NULL CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    viewer_pages integer NOT NULL CHECK (viewer_pages >= 0),
    -- `[{code, count}]` (C20): never a value.
    warnings jsonb NOT NULL DEFAULT '[]' CHECK (jsonb_typeof(warnings) = 'array'),
    generated_by uuid NOT NULL,
    actor_via uuid,
    generated_via text NOT NULL CHECK (generated_via IN ('api', 'flow')),
    flow_run uuid,
    -- Never served (C16): unique per generator.
    idempotency_key text CHECK (idempotency_key ~ '^[A-Za-z0-9_.:-]{1,200}$'),
    -- The bytes `document_usage` counts for it: the PDF, the pages and 64 per record used (C23).
    stored_bytes bigint NOT NULL CHECK (stored_bytes >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    CHECK ((generated_via = 'flow') = (flow_run IS NOT NULL))
);
-- The record's list (C24): newest first.
CREATE INDEX document_record_list ON document (tenant_id, collection, record, created_at DESC, id DESC);
-- C16: a key once per generator.
CREATE UNIQUE INDEX document_idempotency ON document (tenant_id, generated_by, idempotency_key)
    WHERE idempotency_key IS NOT NULL;
-- Retention's age column (C28).
CREATE INDEX document_created ON document (tenant_id, created_at, id);
ALTER TABLE document ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY document FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON document FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE document_content (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    document_id uuid NOT NULL,
    pdf bytea NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, document_id) REFERENCES document (tenant_id, id) ON DELETE CASCADE,
    UNIQUE (tenant_id, document_id)
);
ALTER TABLE document_content ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY document_content FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON document_content FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE document_page (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    document_id uuid NOT NULL,
    number integer NOT NULL CHECK (number >= 1),
    width integer NOT NULL CHECK (width >= 1),
    height integer NOT NULL CHECK (height >= 1),
    png bytea NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, document_id) REFERENCES document (tenant_id, id) ON DELETE CASCADE,
    UNIQUE (tenant_id, document_id, number)
);
ALTER TABLE document_page ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY document_page FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON document_page FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

-- A field the document used (C15): a user collection's field by its `field` row id, so a rename
-- keeps it; a system collection's by name (its fields have no row).
CREATE TABLE document_field (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    document_id uuid NOT NULL,
    collection text NOT NULL,
    field text NOT NULL,
    field_id uuid,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, document_id) REFERENCES document (tenant_id, id) ON DELETE CASCADE,
    UNIQUE (tenant_id, document_id, collection, field)
);
ALTER TABLE document_field ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY document_field FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON document_field FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE document_record (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    document_id uuid NOT NULL,
    collection text NOT NULL,
    record uuid NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, document_id) REFERENCES document (tenant_id, id) ON DELETE CASCADE,
    UNIQUE (tenant_id, document_id, collection, record)
);
-- A record's delete finds the documents that used it (C28 deletes only those of the root).
CREATE INDEX document_record_by_record ON document_record (tenant_id, collection, record);
ALTER TABLE document_record ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY document_record FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON document_record FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE document_view (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    document_id uuid NOT NULL,
    reader uuid NOT NULL,
    viewed_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, document_id) REFERENCES document (tenant_id, id) ON DELETE CASCADE,
    UNIQUE (tenant_id, document_id, reader)
);
CREATE INDEX document_view_reader ON document_view (tenant_id, reader);
ALTER TABLE document_view ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY document_view FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON document_view FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

-- One generation that passed its rates (Generate step 8): pruned after an hour, by the next
-- generation or by retention.
CREATE TABLE document_attempt (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    user_id uuid NOT NULL,
    via text NOT NULL CHECK (via IN ('api', 'flow')),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id)
);
CREATE INDEX document_attempt_tenant ON document_attempt (tenant_id, via, created_at);
CREATE INDEX document_attempt_user ON document_attempt (tenant_id, user_id, via, created_at);
ALTER TABLE document_attempt ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY document_attempt FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON document_attempt FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

-- The tenant's stored document bytes (C23): one row, raised and lowered under the tenant's
-- document lock.
CREATE TABLE document_usage (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    bytes bigint NOT NULL DEFAULT 0 CHECK (bytes >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id)
);
ALTER TABLE document_usage ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY document_usage FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON document_usage FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
