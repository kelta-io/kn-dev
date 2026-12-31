-- Kn-dev spec p11/03: what a model call is for (R12), the drafts of Ask (R19, R27) and the summaries
-- of runs (R30, R37).

ALTER TABLE llm_call ADD COLUMN purpose text NOT NULL DEFAULT 'flow'
    CHECK (purpose IN ('flow', 'report-draft', 'report-summary'));

-- A question about data and what became of it, sealed as one value under the tenant's data key of
-- purpose `documents`: a question can name a person. The open columns say only how it went.
CREATE TABLE report_draft (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    user_id uuid NOT NULL,
    status text NOT NULL
        CHECK (status IN ('queued', 'running', 'completed', 'needsAnswer', 'failed', 'cancelled')),
    step text CHECK (step IN ('choosing', 'drafting', 'repairing')),
    reason text
        CHECK (reason IN ('AI_OFF', 'MODEL_UNAVAILABLE', 'LIMIT_REACHED', 'NOT_UNDERSTOOD', 'TIMED_OUT')),
    content bytea NOT NULL CHECK (octet_length(content) >= 47),
    -- The access it was made with; none before there is an answer.
    fingerprint bytea CHECK (octet_length(fingerprint) = 32),
    created_at timestamptz NOT NULL DEFAULT now(),
    ended_at timestamptz,
    expires_at timestamptz NOT NULL,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, user_id) REFERENCES platform_user (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX report_draft_user ON report_draft (tenant_id, user_id, created_at);
CREATE INDEX report_draft_old ON report_draft (tenant_id, expires_at);

-- The facts of one run and the sentences about them, sealed alike. It goes with its run.
CREATE TABLE report_summary (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    user_id uuid NOT NULL,
    run_id uuid NOT NULL,
    status text NOT NULL CHECK (status IN ('queued', 'running', 'completed', 'failed', 'none')),
    content bytea NOT NULL CHECK (octet_length(content) >= 47),
    fingerprint bytea NOT NULL CHECK (octet_length(fingerprint) = 32),
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, run_id) REFERENCES report_run (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, user_id) REFERENCES platform_user (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX report_summary_user ON report_summary (tenant_id, user_id, created_at);
CREATE INDEX report_summary_run ON report_summary (tenant_id, run_id);
CREATE INDEX report_summary_old ON report_summary (tenant_id, expires_at);

DO $$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['report_draft', 'report_summary'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', t);
        EXECUTE format($p$CREATE POLICY tenant_isolation ON %I FOR ALL
            USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
            WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))$p$, t);
    END LOOP;
END $$;
