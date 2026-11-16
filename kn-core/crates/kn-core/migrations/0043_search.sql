-- Kelta Next core schema 0043 (spec p2/32): search. The index lives on the data side (p8/01):
-- schema `kn_data`, one row per indexable, non-blank field value of a record (§9.3). Its jobs,
-- retries and coverage counts are tenant tables in `public` holding ids and counts only, never a
-- value. No GIN index: with `ts_match_vq` not LEAKPROOF (C20) no plan could read one.
CREATE SCHEMA kn_data;
DO $$ BEGIN EXECUTE format('GRANT USAGE ON SCHEMA kn_data TO %I', session_user); END $$;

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

-- §9.7: durable reindex jobs. `collection_id` NULL is every user collection; one active job per
-- (tenant, collection), the all-collections job included (NULLS NOT DISTINCT).
CREATE TABLE search_reindex (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    collection_id uuid,
    state text NOT NULL CHECK (state IN ('PENDING', 'RUNNING', 'DONE', 'FAILED')),
    generation integer NOT NULL DEFAULT 1,
    pass_generation integer,
    cursor_collection uuid,
    cursor_record uuid,
    indexed bigint NOT NULL DEFAULT 0,
    attempts integer NOT NULL DEFAULT 0,
    error_class text,
    lease_id uuid,
    leased_until timestamptz,
    created_by uuid,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL,
    finished_at timestamptz,
    UNIQUE (tenant_id, id)
);
CREATE UNIQUE INDEX search_reindex_active ON search_reindex (tenant_id, collection_id) NULLS NOT DISTINCT
    WHERE state IN ('PENDING', 'RUNNING');
ALTER TABLE search_reindex ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY search_reindex FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON search_reindex FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

-- §9.5: records whose indexing failed, by id and error class only. The message body never
-- leaves the stream.
CREATE TABLE search_retry (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    collection_id uuid NOT NULL,
    record_id uuid NOT NULL,
    error_class text NOT NULL,
    attempts integer NOT NULL DEFAULT 0,
    next_attempt_at timestamptz NOT NULL,
    first_failed_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, collection_id, record_id)
);
CREATE INDEX search_retry_due ON search_retry (tenant_id, next_attempt_at);
ALTER TABLE search_retry ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY search_retry FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON search_retry FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

-- §9.8: one row per user collection. The published counts change only when a walk ends; the
-- walk's own lease, cursor and running counts sit beside them.
CREATE TABLE search_coverage (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    collection_id uuid NOT NULL,
    indexable bigint,
    indexed bigint,
    missing bigint,
    stale bigint,
    orphan bigint,
    checked_at timestamptz,
    due_at timestamptz NOT NULL,
    lease_id uuid,
    leased_until timestamptz,
    cursor_record uuid,
    walk_indexable bigint NOT NULL DEFAULT 0,
    walk_indexed bigint NOT NULL DEFAULT 0,
    walk_missing bigint NOT NULL DEFAULT 0,
    walk_stale bigint NOT NULL DEFAULT 0,
    walk_orphan bigint NOT NULL DEFAULT 0,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, collection_id)
);
ALTER TABLE search_coverage ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY search_coverage FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON search_coverage FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
