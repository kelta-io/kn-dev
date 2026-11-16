-- Kelta Next core schema 0074 (kn-dev spec p4/04): module invocation.
--
-- `tenant_module.settings` is the install's own setting values by key (C20), and
-- `setting_defaults` each definition's default of the installed version's `module-settings.json`,
-- written by the apply that installs or upgrades it. A call's resolved settings are
-- `setting_defaults || settings`, read with the install in the call's transaction (C21), so no
-- call reads the package.
--
-- `tenant_module_health` is the breaker (C28): one row per install that has failures or is open;
-- no row means closed. It is not on `tenant_module`, so a failing module never touches the
-- install row a notice or an apply locks.
--
-- `tenant_module_budget` counts an install's rate-limited requests in one-minute windows, one
-- row per install: health checks on demand (C32) and credential reads (C24).
--
-- `module_task` is one async action call waiting for its outcome (C10), made before the call and
-- found again by `call_id`. It keeps no foreign key to the install: a task outlives an uninstall,
-- as a log row, and goes with its run's retention.
ALTER TABLE tenant_module
    ADD COLUMN settings jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(settings) = 'object'),
    ADD COLUMN setting_defaults jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(setting_defaults) = 'object');

CREATE TABLE tenant_module_health (
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    tenant_module_id uuid NOT NULL,
    state text NOT NULL DEFAULT 'closed' CHECK (state IN ('closed', 'open')),
    consecutive_failures integer NOT NULL DEFAULT 0 CHECK (consecutive_failures >= 0),
    opened_at timestamptz,
    retry_at timestamptz,
    open_seconds integer CHECK (open_seconds > 0),
    probe_id uuid,
    last_failure jsonb CHECK (last_failure IS NULL OR jsonb_typeof(last_failure) = 'object'),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, tenant_module_id),
    FOREIGN KEY (tenant_id, tenant_module_id) REFERENCES tenant_module (tenant_id, id) ON DELETE CASCADE,
    CHECK ((state = 'open') = (opened_at IS NOT NULL AND retry_at IS NOT NULL AND open_seconds IS NOT NULL
        AND probe_id IS NOT NULL))
);

CREATE TABLE tenant_module_budget (
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    tenant_module_id uuid NOT NULL,
    health_checks integer NOT NULL DEFAULT 0 CHECK (health_checks >= 0),
    health_checks_started_at timestamptz NOT NULL DEFAULT now(),
    credential_reads integer NOT NULL DEFAULT 0 CHECK (credential_reads >= 0),
    credential_reads_started_at timestamptz NOT NULL DEFAULT now(),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, tenant_module_id),
    FOREIGN KEY (tenant_id, tenant_module_id) REFERENCES tenant_module (tenant_id, id) ON DELETE CASCADE
);

CREATE TABLE module_task (
    id uuid NOT NULL,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    tenant_module_id uuid NOT NULL,
    action text NOT NULL CHECK (char_length(action) BETWEEN 1 AND 100),
    run_id uuid NOT NULL,
    step_id uuid NOT NULL,
    call_id uuid NOT NULL,
    status text NOT NULL DEFAULT 'PENDING'
        CHECK (status IN ('PENDING', 'SUCCEEDED', 'FAILED', 'EXPIRED', 'CANCELLED')),
    output jsonb CHECK (output IS NULL OR jsonb_typeof(output) = 'object'),
    error jsonb CHECK (error IS NULL OR jsonb_typeof(error) = 'object'),
    expires_at timestamptz NOT NULL,
    last_heartbeat_at timestamptz,
    completed_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, call_id),
    CHECK ((status = 'PENDING') = (completed_at IS NULL)),
    CHECK (output IS NULL OR status = 'SUCCEEDED'),
    CHECK (error IS NULL OR status = 'FAILED')
);
CREATE INDEX module_task_install_status ON module_task (tenant_id, tenant_module_id, status, created_at DESC);
CREATE INDEX module_task_run ON module_task (tenant_id, run_id);

DO $$
DECLARE
    name text;
BEGIN
    FOREACH name IN ARRAY ARRAY['tenant_module_health', 'tenant_module_budget', 'module_task'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', name);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', name);
        EXECUTE format($p$CREATE POLICY tenant_isolation ON %I FOR ALL
            USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
            WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))$p$, name);
    END LOOP;
END $$;
