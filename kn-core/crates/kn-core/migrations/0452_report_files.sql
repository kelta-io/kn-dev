-- Kn-dev spec p11/05 R14, R15: a report as a file, for the one person who asked for it. The bytes are
-- sealed under the tenant's data key of purpose `documents`, and kept a short while. A file its
-- person deleted keeps its row, empty, until its time is over: it counts in their hour (R19).
CREATE TABLE report_file (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    report_id uuid NOT NULL,
    user_id uuid NOT NULL,
    -- Where its person worked when they asked: the access it is made with, and checked with again
    -- when it is mailed (R22). Not where the row sits, so not `org_node_id`.
    node_id uuid NOT NULL,
    assignment_id uuid,
    status text NOT NULL DEFAULT 'queued'
        CHECK (status IN ('queued', 'running', 'completed', 'failed', 'deleted')),
    format text NOT NULL CHECK (format IN ('pdf', 'xlsx', 'csv')),
    dataset text,
    -- The chosen values and the time zone, until it has ended: never served.
    request jsonb,
    name text,
    content bytea CHECK (octet_length(content) >= 47),
    -- The bytes before they were sealed.
    size bigint NOT NULL DEFAULT 0 CHECK (size >= 0),
    -- Whether rows of records are in it (R17, R18).
    records boolean NOT NULL DEFAULT false,
    fingerprint bytea CHECK (octet_length(fingerprint) = 32),
    problem jsonb,
    email_me boolean NOT NULL DEFAULT false,
    mailed_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL,
    CHECK ((status = 'completed') = (num_nonnulls(content, fingerprint, name) = 3)),
    CHECK (status = 'completed' OR num_nonnulls(content, name) = 0),
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, report_id) REFERENCES report (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, user_id) REFERENCES platform_user (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX report_file_user ON report_file (tenant_id, user_id, created_at);
CREATE INDEX report_file_report ON report_file (tenant_id, report_id);
CREATE INDEX report_file_old ON report_file (tenant_id, expires_at);

ALTER TABLE report_file ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY report_file FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON report_file FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
