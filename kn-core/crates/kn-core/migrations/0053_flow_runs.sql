-- Kelta Next core schema 0052 (spec p3/03): flow runs. `flow_run` is the `flow-runs` log: the
-- served columns, and the engine's own (the run state, the state it is at, the token of the one
-- step job that may run it, what it waits for), which no collection maps. `flow_run_step` is the
-- `flow-run-steps` log: one row per attempt of a state, by the flow's step-logging level. A run
-- keeps its flow's name and version when the flow is deleted (C17); its steps go with it.

CREATE TABLE flow_run (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    flow_id uuid,
    flow_name text NOT NULL,
    flow_version integer NOT NULL CHECK (flow_version >= 0),
    status text NOT NULL
        CHECK (status IN ('QUEUED', 'RUNNING', 'WAITING', 'SUCCEEDED', 'FAILED', 'CANCELLED')),
    test boolean NOT NULL DEFAULT false,
    trigger jsonb NOT NULL,
    input jsonb NOT NULL DEFAULT '{}',
    output jsonb,
    error jsonb,
    actor_id uuid,
    actor_source text NOT NULL CHECK (actor_source IN ('CALLER', 'RUN_AS', 'ORIGINAL', 'PARENT')),
    queued_at timestamptz NOT NULL DEFAULT now(),
    started_at timestamptz,
    finished_at timestamptz,
    step_count integer NOT NULL DEFAULT 0,
    mode text CHECK (mode IN ('full', 'from-failure')),
    parent_run_id uuid,
    retry_of_id uuid,
    job_run_id uuid,
    -- The engine's columns (spec p3/03 C4, C9, C10, C13).
    root_run_id uuid,
    depth integer NOT NULL DEFAULT 0,
    tree_steps integer NOT NULL DEFAULT 0,
    machine text NOT NULL DEFAULT '',
    step_logging text NOT NULL DEFAULT 'full' CHECK (step_logging IN ('full', 'errors', 'none')),
    state jsonb,
    current_state text,
    attempt integer NOT NULL DEFAULT 1,
    step_id uuid,
    step_started_at timestamptz,
    wake uuid,
    awaiting jsonb,
    parent_wait uuid,
    child_index integer,
    deadline_at timestamptz,
    resume_state jsonb,
    resume_at text,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, flow_id) REFERENCES flow (tenant_id, id) ON DELETE SET NULL (flow_id),
    FOREIGN KEY (tenant_id, job_run_id) REFERENCES job_run (tenant_id, id) ON DELETE SET NULL (job_run_id)
);
-- A flow's runs, newest first (the list's filter[flow], the delete guard).
CREATE INDEX flow_run_flow ON flow_run (tenant_id, flow_id, queued_at DESC);
-- A run's children (filter[parentRun], a parent's wake, cancel).
CREATE INDEX flow_run_parent ON flow_run (tenant_id, parent_run_id) WHERE parent_run_id IS NOT NULL;
-- A run tree (cancel, the run limits).
CREATE INDEX flow_run_root ON flow_run (tenant_id, root_run_id) WHERE root_run_id IS NOT NULL;
-- A scheduled run's flow run (filter[jobRun]; flow.run's idempotent start).
CREATE UNIQUE INDEX flow_run_job_run ON flow_run (tenant_id, job_run_id) WHERE job_run_id IS NOT NULL;
-- Retention's age column (spec p3/04): final runs by when they ended.
CREATE INDEX flow_run_finished ON flow_run (tenant_id, finished_at, id) WHERE finished_at IS NOT NULL;
ALTER TABLE flow_run ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY flow_run FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON flow_run FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE flow_run_step (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    run_id uuid NOT NULL,
    sequence integer NOT NULL CHECK (sequence >= 1),
    state_name text NOT NULL,
    state_type text NOT NULL,
    tool text,
    status text NOT NULL CHECK (status IN ('RUNNING', 'SUCCEEDED', 'FAILED')),
    attempt integer NOT NULL DEFAULT 1 CHECK (attempt >= 1),
    caught boolean NOT NULL DEFAULT false,
    retrying boolean NOT NULL DEFAULT false,
    input jsonb,
    output jsonb,
    truncated boolean NOT NULL DEFAULT false,
    error jsonb,
    started_at timestamptz NOT NULL,
    finished_at timestamptz,
    duration_ms integer,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, run_id) REFERENCES flow_run (tenant_id, id) ON DELETE CASCADE
);
-- A run's steps in order.
CREATE INDEX flow_run_step_run ON flow_run_step (tenant_id, run_id, sequence);
ALTER TABLE flow_run_step ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY flow_run_step FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON flow_run_step FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
