-- Kelta Next core schema 0301 (kn-dev spec p10/06 R1, R6, R16): calculation runs.
-- `calculation_kind` is the `calculation-kinds` catalog (a package's rows). `calculation_run` is the
-- `calculation-runs` collection, written by the run routes and the engine. `calculation_subject`
-- holds one row per subject (status, hashes, engine digest); `calculation_subject_input` the stored
-- input document of each (R9, R16), never served. Subject and input rows follow their run's node.
CREATE TABLE calculation_kind (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    key text NOT NULL,
    display_name text NOT NULL,
    description text NOT NULL,
    owner text NOT NULL,
    engine jsonb NOT NULL,
    subject_collection text NOT NULL,
    params jsonb NOT NULL DEFAULT '{}'::jsonb,
    as_of_required boolean NOT NULL DEFAULT true,
    inputs jsonb NOT NULL DEFAULT '[]'::jsonb,
    pins text,
    outputs jsonb NOT NULL DEFAULT '[]'::jsonb,
    permission text NOT NULL DEFAULT 'RUN_CALCULATIONS',
    timeout_seconds integer CHECK (timeout_seconds IS NULL OR timeout_seconds > 0),
    since text,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, key)
);
ALTER TABLE calculation_kind ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY calculation_kind FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON calculation_kind FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

CREATE TABLE calculation_run (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    org_node_id uuid NOT NULL,
    kind text NOT NULL,
    key text NOT NULL CHECK (char_length(key) BETWEEN 1 AND 100),
    version integer NOT NULL CHECK (version >= 1),
    mode text NOT NULL CHECK (mode IN ('CALCULATE', 'VERIFY')),
    as_of date,
    params jsonb NOT NULL DEFAULT '{}'::jsonb,
    subjects jsonb NOT NULL,
    failure_policy jsonb NOT NULL DEFAULT '{"mode":"stop"}'::jsonb,
    status text NOT NULL CHECK (status IN ('QUEUED', 'PLANNING', 'CALCULATING', 'CALCULATED', 'CLOSED', 'FAILED', 'CANCELLED')),
    snapshot_id uuid,
    engine jsonb,
    subjects_total integer NOT NULL DEFAULT 0,
    subjects_skipped integer NOT NULL DEFAULT 0,
    subjects_succeeded integer NOT NULL DEFAULT 0,
    subjects_failed integer NOT NULL DEFAULT 0,
    subjects_matched integer NOT NULL DEFAULT 0,
    subjects_differ integer NOT NULL DEFAULT 0,
    subjects_missing integer NOT NULL DEFAULT 0,
    chunks_total integer NOT NULL DEFAULT 0,
    chunks_done integer NOT NULL DEFAULT 0,
    result_records integer NOT NULL DEFAULT 0,
    queued_at timestamptz NOT NULL DEFAULT now(),
    planned_at timestamptz,
    started_at timestamptz,
    calculated_at timestamptz,
    closed_at timestamptz,
    finished_at timestamptz,
    error_code text,
    reason text,
    owner_id uuid NOT NULL,
    supersedes_id uuid,
    verifies_id uuid,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, kind, key, version),
    -- R25: a closed run's snapshot is held: it cannot be deleted while a run names it.
    FOREIGN KEY (tenant_id, snapshot_id) REFERENCES data_snapshot (tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, supersedes_id) REFERENCES calculation_run (tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, verifies_id) REFERENCES calculation_run (tenant_id, id) ON DELETE RESTRICT
);
CREATE INDEX calculation_run_key ON calculation_run (tenant_id, kind, key, version DESC);
CREATE INDEX calculation_run_status ON calculation_run (tenant_id, status, queued_at, id);
CREATE INDEX no_calculation_run ON calculation_run (tenant_id, org_node_id, created_at, id);
ALTER TABLE calculation_run ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY calculation_run FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON calculation_run FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
CREATE POLICY org_node_reach ON public.calculation_run AS RESTRICTIVE FOR ALL TO SESSION_USER
    USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)))
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_insert ON public.calculation_run AS RESTRICTIVE FOR INSERT TO kn_org_root
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_update ON public.calculation_run AS RESTRICTIVE FOR UPDATE TO kn_org_root
    USING (true) WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));

CREATE TABLE calculation_subject (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    org_node_id uuid NOT NULL,
    run_id uuid NOT NULL,
    ordinal integer NOT NULL,
    subject_id uuid NOT NULL,
    status text NOT NULL CHECK (status IN ('PENDING', 'SUCCEEDED', 'FAILED')),
    attempts integer NOT NULL DEFAULT 0,
    input_hash text,
    result_hash text,
    engine_digest text,
    error_code text,
    error_cause text,
    duration_ms integer,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, run_id, ordinal),
    FOREIGN KEY (tenant_id, run_id) REFERENCES calculation_run (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX calculation_subject_status ON calculation_subject (tenant_id, run_id, status, ordinal);
CREATE INDEX calculation_subject_error ON calculation_subject (tenant_id, run_id, error_code) WHERE error_code IS NOT NULL;
CREATE INDEX no_calculation_subject ON calculation_subject (tenant_id, org_node_id, created_at, id);
ALTER TABLE calculation_subject ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY calculation_subject FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON calculation_subject FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
CREATE POLICY org_node_reach ON public.calculation_subject AS RESTRICTIVE FOR ALL TO SESSION_USER
    USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)))
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_insert ON public.calculation_subject AS RESTRICTIVE FOR INSERT TO kn_org_root
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_update ON public.calculation_subject AS RESTRICTIVE FOR UPDATE TO kn_org_root
    USING (true) WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));

CREATE TABLE calculation_subject_input (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    org_node_id uuid NOT NULL,
    run_id uuid NOT NULL,
    ordinal integer NOT NULL,
    document jsonb NOT NULL,
    bytes integer NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, run_id, ordinal),
    FOREIGN KEY (tenant_id, run_id) REFERENCES calculation_run (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX no_calculation_subject_input ON calculation_subject_input (tenant_id, org_node_id, created_at, id);
ALTER TABLE calculation_subject_input ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY calculation_subject_input FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON calculation_subject_input FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
CREATE POLICY org_node_reach ON public.calculation_subject_input AS RESTRICTIVE FOR ALL TO SESSION_USER
    USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)))
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_insert ON public.calculation_subject_input AS RESTRICTIVE FOR INSERT TO kn_org_root
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_update ON public.calculation_subject_input AS RESTRICTIVE FOR UPDATE TO kn_org_root
    USING (true) WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));

-- R10, R22: a calculation run's result row is `CALCULATION` in the record's history, attributed to
-- the run's owner.
ALTER TABLE data_record_version DROP CONSTRAINT data_record_version_change_source_check;
ALTER TABLE data_record_version ADD CONSTRAINT data_record_version_change_source_check
    CHECK (change_source IN ('API', 'WORKFLOW', 'SYSTEM', 'IMPORT', 'APPROVAL', 'BULK', 'CALCULATION'));
