-- Kelta Next core schema 0109 (kn-dev spec p6/09): bulk record jobs. `bulk_job` is the
-- `bulk-jobs` log: one file, one collection, one operation, its status and counts. `bulk_job_row`
-- holds the parsed rows a job has yet to apply (C9): no collection maps it, and the transaction
-- that makes the job final deletes them. `bulk_job_result` is the `bulk-job-results` log: one row
-- per data row, written by the batch's store with no pipeline (C9). A record version names the
-- job whose row wrote it (C19).

CREATE TABLE bulk_job (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    operation text NOT NULL CHECK (operation IN ('insert', 'update', 'upsert', 'delete')),
    collection text NOT NULL,
    -- The collection's definition row id at create (C9 compares it with the live one); no
    -- foreign key, like the `*By` lookups: a deleted collection leaves the id to compare.
    collection_ref_id uuid NOT NULL,
    match_field text,
    delimiter text CHECK (delimiter IN (',', ';', E'\t', '|')),
    -- `file_name` and `columns` are written by the create's effect (C22 serves them per reader):
    -- no collection field maps them.
    file_name text NOT NULL DEFAULT '',
    format text NOT NULL CHECK (format IN ('csv', 'json', 'xlsx')),
    file_bytes integer NOT NULL CHECK (file_bytes >= 0),
    columns jsonb NOT NULL DEFAULT '[]',
    dry_run boolean NOT NULL DEFAULT false,
    status text NOT NULL CHECK (status IN ('QUEUED', 'RUNNING', 'COMPLETED', 'FAILED', 'CANCELLED')),
    error_code text CHECK (error_code IN ('ACTOR_UNAVAILABLE', 'CREDENTIAL_REVOKED', 'COLLECTION_GONE',
                                          'TIMEOUT', 'EXHAUSTED', 'ABANDONED')),
    rows_total integer NOT NULL CHECK (rows_total >= 1),
    rows_processed integer NOT NULL DEFAULT 0 CHECK (rows_processed >= 0),
    rows_succeeded integer NOT NULL DEFAULT 0 CHECK (rows_succeeded >= 0),
    rows_failed integer NOT NULL DEFAULT 0 CHECK (rows_failed >= 0),
    started_at timestamptz,
    finished_at timestamptz,
    cancelled_at timestamptz,
    cancelled_by uuid,
    -- The creating credential (C2, review S5): `{kind: pat | app, id}`, server-only; null for a
    -- browser session.
    credential jsonb,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    CHECK (rows_processed = rows_succeeded + rows_failed),
    CHECK (rows_processed <= rows_total),
    CHECK ((status = 'FAILED') = (error_code IS NOT NULL))
);
-- The active-job limits (C6): the tenant's and an owner's QUEUED or RUNNING jobs.
CREATE INDEX bulk_job_active ON bulk_job (tenant_id, created_by) WHERE status IN ('QUEUED', 'RUNNING');
-- Retention's age column (C15): final jobs by when they ended.
CREATE INDEX bulk_job_finished ON bulk_job (tenant_id, finished_at, id) WHERE finished_at IS NOT NULL;
ALTER TABLE bulk_job ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY bulk_job FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON bulk_job FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE bulk_job_row (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    job_id uuid NOT NULL,
    "row" integer NOT NULL CHECK ("row" >= 1),
    -- The row's cells by column; an absent cell is no member. Never a protected field's (C8).
    cells jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, job_id, "row"),
    FOREIGN KEY (tenant_id, job_id) REFERENCES bulk_job (tenant_id, id) ON DELETE CASCADE
);
ALTER TABLE bulk_job_row ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY bulk_job_row FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON bulk_job_row FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE bulk_job_result (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    job_id uuid NOT NULL,
    collection_ref_id uuid NOT NULL,
    owner_id uuid,
    "row" integer NOT NULL CHECK ("row" >= 1),
    outcome text NOT NULL CHECK (outcome IN ('SUCCEEDED', 'FAILED')),
    action text CHECK (action IN ('created', 'updated', 'deleted')),
    record_id uuid,
    errors jsonb NOT NULL DEFAULT '[]',
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    -- C9's backstop: each data row has exactly one result.
    UNIQUE (tenant_id, job_id, "row"),
    CHECK ((outcome = 'SUCCEEDED') = (action IS NOT NULL)),
    FOREIGN KEY (tenant_id, job_id) REFERENCES bulk_job (tenant_id, id) ON DELETE CASCADE
);
ALTER TABLE bulk_job_result ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY bulk_job_result FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON bulk_job_result FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

-- C19: a bulk row's write is `BULK` in the record's history and names its job. No foreign key:
-- history keeps naming a deleted job (C14, review N7).
ALTER TABLE data_record_version ADD COLUMN bulk_job_id uuid;
ALTER TABLE data_record_version DROP CONSTRAINT data_record_version_change_source_check;
ALTER TABLE data_record_version ADD CONSTRAINT data_record_version_change_source_check
    CHECK (change_source IN ('API', 'WORKFLOW', 'SYSTEM', 'IMPORT', 'APPROVAL', 'BULK'));
