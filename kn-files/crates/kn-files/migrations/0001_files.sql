-- kn-files' own schema (kn-dev spec p6/04 C1, C2, C5): the attachment rows, the audit queue
-- (kn-outbox's five queue tables, the kn-outbox shape kn-notify uses) and the audit pending
-- records (kn-audit's `sql/pending.sql`, written out in schema `files`, as kn-identity's 0004).
-- The bytes are objects in the store, never rows here.
CREATE SCHEMA files;
DO $$ BEGIN EXECUTE format('GRANT USAGE ON SCHEMA files TO %I', session_user); END $$;

-- One file on one record. The object key is `t/<tenant_id>/a/<id>` (C5): built from the ids, so
-- no column holds it. `etag` is the stored object's at completion (B3); `checked_at` orders the
-- sweep's parent check and `compared_at` its ETag comparison (C12).
CREATE TABLE files.attachment (
    id uuid NOT NULL,
    tenant_id uuid NOT NULL REFERENCES public.tenant (id) ON DELETE RESTRICT,
    collection text NOT NULL CHECK (char_length(collection) BETWEEN 1 AND 255),
    record text NOT NULL CHECK (char_length(record) BETWEEN 1 AND 64),
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 255),
    size bigint NOT NULL CHECK (size >= 1),
    declared_type text NOT NULL CHECK (char_length(declared_type) BETWEEN 3 AND 255),
    sha256 text NOT NULL CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    content_type text CHECK (content_type IS NULL OR char_length(content_type) BETWEEN 3 AND 255),
    status text NOT NULL DEFAULT 'PENDING' CHECK (status IN ('PENDING', 'STORED', 'DELETING')),
    created_by_type text NOT NULL CHECK (created_by_type IN ('user', 'module')),
    created_by_id uuid NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    stored_at timestamptz,
    etag text CHECK (etag IS NULL OR char_length(etag) BETWEEN 1 AND 255),
    checked_at timestamptz,
    compared_at timestamptz,
    deleting_at timestamptz,
    delete_reason text CHECK (delete_reason IS NULL OR delete_reason IN
        ('caller', 'parent-deleted', 'parent-gone', 'expired', 'type-refused', 'mismatch')),
    PRIMARY KEY (id),
    UNIQUE (tenant_id, id),
    CHECK ((status = 'STORED') = (stored_at IS NOT NULL AND etag IS NOT NULL AND content_type IS NOT NULL)
           OR status = 'DELETING'),
    CHECK ((status = 'DELETING') = (deleting_at IS NOT NULL AND delete_reason IS NOT NULL))
);
-- A parent's rows (list, count, the consumer); the tenant's bytes; the sweep's three orders.
CREATE INDEX attachment_parent ON files.attachment (tenant_id, collection, record, created_at DESC, id DESC);
CREATE INDEX attachment_stored_checked ON files.attachment (tenant_id, checked_at NULLS FIRST, id)
    WHERE status = 'STORED';
CREATE INDEX attachment_stored_compared ON files.attachment (tenant_id, compared_at NULLS FIRST, id)
    WHERE status = 'STORED';
CREATE INDEX attachment_pending ON files.attachment (tenant_id, created_at) WHERE status = 'PENDING';
CREATE INDEX attachment_deleting ON files.attachment (tenant_id, created_at) WHERE status = 'DELETING';
ALTER TABLE files.attachment ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY files.attachment FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON files.attachment FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

-- The pending-delivery evidence: a row is deleted only after core answers STORED for its digest.
CREATE TABLE files.audit_pending (
    event_id uuid NOT NULL,
    tenant_id uuid NOT NULL REFERENCES public.tenant (id) ON DELETE RESTRICT,
    lane text NOT NULL,
    producer text NOT NULL,
    schema_version text NOT NULL,
    digest bytea NOT NULL,
    payload bytea NOT NULL,
    platform_actor text,
    charged_bytes bigint NOT NULL,
    next_attempt_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, event_id)
);
CREATE INDEX audit_pending_tenant_lane ON files.audit_pending (tenant_id, lane);
CREATE INDEX audit_pending_tenant_due ON files.audit_pending (tenant_id, next_attempt_at);
ALTER TABLE files.audit_pending ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY files.audit_pending FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON files.audit_pending FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

-- kn-outbox's queue tables: the audit queue. The platform queue stays empty; the shared relay and
-- dead-letter tools require all five tables.
CREATE TABLE files.outbox (
    partition smallint NOT NULL,
    seq bigint GENERATED ALWAYS AS IDENTITY,
    id uuid NOT NULL,
    tenant_id uuid NOT NULL REFERENCES public.tenant (id) ON DELETE RESTRICT,
    kind text NOT NULL,
    headers jsonb NOT NULL,
    payload bytea NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (partition, seq)
) WITH (autovacuum_vacuum_scale_factor = 0, autovacuum_vacuum_threshold = 5000,
        autovacuum_vacuum_cost_delay = 0);
ALTER TABLE files.outbox ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY files.outbox FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON files.outbox FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE files.outbox_dead (
    partition smallint NOT NULL,
    seq bigint PRIMARY KEY,
    id uuid NOT NULL,
    tenant_id uuid NOT NULL REFERENCES public.tenant (id) ON DELETE RESTRICT,
    kind text NOT NULL,
    headers jsonb NOT NULL,
    payload bytea NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    dead_at timestamptz NOT NULL DEFAULT now(),
    reason text NOT NULL
);
ALTER TABLE files.outbox_dead ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY files.outbox_dead FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON files.outbox_dead FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE files.platform_outbox (
    partition smallint NOT NULL,
    seq bigint GENERATED ALWAYS AS IDENTITY,
    id uuid NOT NULL,
    kind text NOT NULL,
    headers jsonb NOT NULL,
    payload bytea NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (partition, seq)
) WITH (autovacuum_vacuum_scale_factor = 0, autovacuum_vacuum_threshold = 5000,
        autovacuum_vacuum_cost_delay = 0);
ALTER TABLE files.platform_outbox ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY files.platform_outbox FORCE ROW LEVEL SECURITY;

CREATE TABLE files.platform_outbox_dead (
    partition smallint NOT NULL,
    seq bigint PRIMARY KEY,
    id uuid NOT NULL,
    kind text NOT NULL,
    headers jsonb NOT NULL,
    payload bytea NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    dead_at timestamptz NOT NULL DEFAULT now(),
    reason text NOT NULL
);
ALTER TABLE files.platform_outbox_dead ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY files.platform_outbox_dead FORCE ROW LEVEL SECURITY;

-- One row per partition, shared by both queues. The row count is the partition count every
-- process reads at startup (Q3); the rows must be exactly 0 to P - 1. Changing it is a migration
-- that runs only with both queues empty and every writer stopped.
CREATE TABLE files.outbox_partition (
    partition smallint PRIMARY KEY,
    created_at timestamptz NOT NULL DEFAULT now()
);
ALTER TABLE files.outbox_partition ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY files.outbox_partition FORCE ROW LEVEL SECURITY;
INSERT INTO files.outbox_partition (partition) SELECT generate_series(0, 15);
