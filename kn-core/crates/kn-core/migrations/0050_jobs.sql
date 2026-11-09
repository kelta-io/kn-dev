-- Kelta Next core schema 0049 (spec p3/01): jobs and schedules. `job_queue` and `job_queue_dead`
-- are kn-jobs' durable queue, its `sql/jobs.sql` written out once (checked by
-- `kn_jobs::testing::check_queue_tables`). `job_type` is the `job-types` catalog, `scheduled_job`
-- the `scheduled-jobs` config type (its `next_run_at`, `last_run_at` and `last_status` are the
-- scheduler's, never config), and `job_run` the `job-runs` log. A run goes with its scheduled job.

CREATE TABLE job_queue (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    kind text NOT NULL,
    payload jsonb NOT NULL,
    run_at timestamptz NOT NULL,
    attempts integer NOT NULL DEFAULT 0,
    max_attempts integer NOT NULL,
    backoff_seconds integer NOT NULL,
    timeout_seconds integer NOT NULL,
    lease uuid,
    leased_until timestamptz,
    last_error text,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    CHECK (attempts >= 0),
    CHECK (max_attempts >= 1),
    CHECK (backoff_seconds >= 0),
    CHECK (timeout_seconds >= 1),
    CHECK ((lease IS NULL) = (leased_until IS NULL))
);
-- The claim's two paths: due rows nobody holds, and leases that ran out.
CREATE INDEX job_queue_due ON job_queue (run_at, id) WHERE lease IS NULL;
CREATE INDEX job_queue_leased ON job_queue (leased_until, tenant_id) WHERE lease IS NOT NULL;
ALTER TABLE job_queue ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY job_queue FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON job_queue FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE job_queue_dead (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    kind text NOT NULL,
    payload jsonb NOT NULL,
    attempts integer NOT NULL,
    max_attempts integer NOT NULL,
    backoff_seconds integer NOT NULL,
    timeout_seconds integer NOT NULL,
    last_error text,
    reason text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    dead_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id)
);
ALTER TABLE job_queue_dead ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY job_queue_dead FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON job_queue_dead FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE job_type (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    key text NOT NULL CHECK (char_length(key) BETWEEN 1 AND 100),
    display_name text NOT NULL,
    description text NOT NULL,
    owner text NOT NULL,
    scopes jsonb NOT NULL CHECK (jsonb_typeof(scopes) = 'array'),
    runs_as text NOT NULL,
    parameters_schema jsonb NOT NULL,
    output_schema jsonb NOT NULL,
    timeout_seconds integer NOT NULL CHECK (timeout_seconds >= 1),
    retry jsonb NOT NULL,
    since text,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, key)
);
ALTER TABLE job_type ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY job_type FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON job_type FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE scheduled_job (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 63),
    description text,
    job_type text NOT NULL,
    parameters jsonb NOT NULL DEFAULT '{}',
    cron text NOT NULL,
    time_zone text NOT NULL DEFAULT 'UTC',
    active boolean NOT NULL DEFAULT true,
    overlap text NOT NULL DEFAULT 'skip',
    missed_runs text NOT NULL DEFAULT 'once',
    timeout_seconds integer CHECK (timeout_seconds >= 1),
    run_as text,
    next_run_at timestamptz,
    last_run_at timestamptz,
    last_status text,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);
-- The scheduler's scan: active rows by their next slot (a null slot is computed first).
CREATE INDEX scheduled_job_due ON scheduled_job (tenant_id, next_run_at) WHERE active;
ALTER TABLE scheduled_job ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY scheduled_job FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON scheduled_job FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE job_run (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    scheduled_job_id uuid NOT NULL,
    job_type text NOT NULL,
    trigger text NOT NULL CHECK (trigger IN ('SCHEDULE', 'MANUAL')),
    due_at timestamptz NOT NULL,
    status text NOT NULL
        CHECK (status IN ('QUEUED', 'RUNNING', 'SUCCEEDED', 'FAILED', 'SKIPPED', 'CANCELLED')),
    reason text,
    error_code text,
    error_detail text,
    attempts integer NOT NULL DEFAULT 0,
    queued_at timestamptz NOT NULL,
    started_at timestamptz,
    finished_at timestamptz,
    duration_ms integer,
    dry_run boolean,
    output jsonb,
    requested_by_id uuid,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, scheduled_job_id) REFERENCES scheduled_job (tenant_id, id) ON DELETE CASCADE
);
-- A job's runs, newest first (the run list, run now's overlap check, the newest final run).
CREATE INDEX job_run_job ON job_run (tenant_id, scheduled_job_id, queued_at DESC);
-- Retention's age column (spec p3/04 C4): final runs by when they ended.
CREATE INDEX job_run_finished ON job_run (tenant_id, finished_at, id) WHERE finished_at IS NOT NULL;
ALTER TABLE job_run ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY job_run FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON job_run FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
