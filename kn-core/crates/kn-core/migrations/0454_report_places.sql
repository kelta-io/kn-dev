-- Kn-dev spec p11/07: reports on records, on Home and in flows.

-- R7: the collections a record of which its parameters take. Worked out from the definition by every
-- write there is, and served to nobody: a definition may be withheld, and this says what is in it.
ALTER TABLE report ADD COLUMN parameter_collections jsonb
    GENERATED ALWAYS AS (jsonb_path_query_array(definition, '$.parameters[*] ? (@.type == "reference").collection')) STORED;

-- R5: what the kept result of a live run answers again, as one hash. R26: what it cost.
ALTER TABLE report_run
    ADD COLUMN reuse_key bytea CHECK (octet_length(reuse_key) = 32),
    ADD COLUMN rows_read bigint CHECK (rows_read >= 0),
    ADD COLUMN database_ms integer CHECK (database_ms >= 0);
CREATE INDEX report_run_reuse ON report_run (tenant_id, user_id, report_id, reuse_key, started_at DESC)
    WHERE reuse_key IS NOT NULL;

-- R17b: a flow that sends a report, by its name: a name never changes, so this outlives a change, a
-- deletion and a new install of the flow. Its id is what a message's stop names.
CREATE TABLE report_flow_sender (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    flow text NOT NULL CHECK (char_length(flow) BETWEEN 1 AND 63),
    report_id uuid NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, flow, report_id),
    FOREIGN KEY (tenant_id, report_id) REFERENCES report (tenant_id, id) ON DELETE CASCADE
);
ALTER TABLE report_flow_sender ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY report_flow_sender FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON report_flow_sender FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

-- R17: a run is a schedule's, a flow's or a test.
ALTER TABLE report_schedule_run ADD COLUMN sender_id uuid,
    ADD FOREIGN KEY (tenant_id, sender_id) REFERENCES report_flow_sender (tenant_id, id) ON DELETE CASCADE,
    DROP CONSTRAINT report_schedule_run_check,
    ADD CONSTRAINT report_schedule_run_origin CHECK (num_nonnulls(schedule_id, sender_id) + test::integer = 1);
CREATE INDEX report_schedule_run_sender ON report_schedule_run (tenant_id, sender_id, created_at DESC)
    WHERE sender_id IS NOT NULL;

-- The stop of a flow's messages holds whoever it runs as.
ALTER TABLE report_delivery_stop ALTER COLUMN owner_id DROP NOT NULL;
COMMENT ON COLUMN report_delivery_stop.schedule_id IS 'A report_schedule, a report_schedule_gone or a report_flow_sender';

-- R5: how often a workspace's kept results were forgotten. A run that read before an erasure and ends
-- after it keeps nothing.
CREATE TABLE report_result_epoch (
    tenant_id uuid PRIMARY KEY REFERENCES tenant (id) ON DELETE RESTRICT,
    epoch bigint NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
ALTER TABLE report_result_epoch ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY report_result_epoch FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON report_result_epoch FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
