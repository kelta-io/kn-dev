-- Kelta Next core schema 0061 (kn-dev spec p3/11): approvals. `approval_process` is the
-- `approval-processes` config type: one document per process, its steps and field updates JSON.
-- `approval_request` is one submission of one record, keyed by the record's collection name (a
-- collection's name is immutable) and id, with a copy of its process pinned at submit (C4): at
-- most one `PENDING` request per record, the index the record lock probes (C11).
-- `approval_assignment` is one approver of one started step. History of a user record names the
-- request an approval wrote it through (C10).

CREATE TABLE approval_process (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100),
    display_name text NOT NULL,
    description text,
    collection text NOT NULL,
    active boolean NOT NULL DEFAULT true,
    "order" integer NOT NULL DEFAULT 0,
    condition text,
    record_editability text NOT NULL DEFAULT 'LOCKED' CHECK (record_editability IN ('LOCKED', 'ADMIN_ONLY')),
    submitter_field text,
    allow_recall boolean NOT NULL DEFAULT true,
    allow_self_approval boolean NOT NULL DEFAULT false,
    field_updates jsonb CHECK (field_updates IS NULL OR jsonb_typeof(field_updates) = 'object'),
    steps jsonb NOT NULL CHECK (jsonb_typeof(steps) = 'array'),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);
-- Submit's choice: a collection's active processes by order, then name (C3).
CREATE INDEX approval_process_collection ON approval_process (tenant_id, collection, "order", name);
ALTER TABLE approval_process ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY approval_process FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON approval_process FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE approval_request (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    collection_name text NOT NULL,
    record_id uuid NOT NULL,
    process_id uuid,
    status text NOT NULL CHECK (status IN ('PENDING', 'APPROVED', 'REJECTED', 'RECALLED', 'CANCELLED')),
    comment text,
    completion_comment text,
    current_step text,
    submitted_at timestamptz NOT NULL DEFAULT now(),
    completed_at timestamptz,
    submitted_by uuid NOT NULL,
    completed_by uuid,
    -- The process as submitted (C4): steps, approvers, field updates, editability, recall and
    -- self-approval, and the index of the started step. Never served.
    pinned jsonb NOT NULL CHECK (jsonb_typeof(pinned) = 'object'),
    record_editability text NOT NULL CHECK (record_editability IN ('LOCKED', 'ADMIN_ONLY')),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    -- A deleted process leaves its final requests (its delete waits for the pending ones, C4).
    FOREIGN KEY (tenant_id, process_id) REFERENCES approval_process (tenant_id, id) ON DELETE SET NULL (process_id)
);
-- R5: one pending request per record; the record lock's probe (C11).
CREATE UNIQUE INDEX approval_request_pending ON approval_request (tenant_id, collection_name, record_id)
    WHERE status = 'PENDING';
-- The record path (C13): a record's requests, newest first.
CREATE INDEX approval_request_record ON approval_request (tenant_id, collection_name, record_id, submitted_at DESC);
CREATE INDEX approval_request_submitter ON approval_request (tenant_id, submitted_by, submitted_at DESC);
-- A process's pending requests (its delete guard, C4).
CREATE INDEX approval_request_process ON approval_request (tenant_id, process_id) WHERE status = 'PENDING';
ALTER TABLE approval_request ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY approval_request FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON approval_request FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE approval_assignment (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    request_id uuid NOT NULL,
    approver_id uuid NOT NULL,
    status text NOT NULL CHECK (status IN ('PENDING', 'APPROVED', 'REJECTED', 'CANCELLED')),
    step text NOT NULL,
    step_index integer NOT NULL CHECK (step_index >= 0),
    -- Copied from the request when the row is written (spec p3/12 C5).
    collection_name text NOT NULL,
    record_id uuid NOT NULL,
    submitted_by uuid NOT NULL,
    comment text,
    decided_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, request_id) REFERENCES approval_request (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX approval_assignment_request ON approval_assignment (tenant_id, request_id, step_index);
-- An approver's inbox (spec p3/12) and the pending-approver read (C14).
CREATE INDEX approval_assignment_approver ON approval_assignment (tenant_id, approver_id, status, created_at DESC);
CREATE INDEX approval_assignment_record ON approval_assignment (tenant_id, collection_name, record_id);
ALTER TABLE approval_assignment ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY approval_assignment FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON approval_assignment FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

-- C10: an approval's write is `APPROVAL` in the record's history and names its request.
ALTER TABLE data_record_version ADD COLUMN approval_request_id uuid;
ALTER TABLE data_record_version DROP CONSTRAINT data_record_version_change_source_check;
ALTER TABLE data_record_version ADD CONSTRAINT data_record_version_change_source_check
    CHECK (change_source IN ('API', 'WORKFLOW', 'SYSTEM', 'IMPORT', 'APPROVAL'));
