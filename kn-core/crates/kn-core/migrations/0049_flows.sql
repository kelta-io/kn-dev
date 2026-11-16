-- Kelta Next core schema 0049 (spec p3/02): the automation config types. `flow` is the `flows`
-- collection, a tenant's automations; `flow_tool` the `flow-tools` catalog (package rows and a
-- tenant's subflow tools); `trigger_type` the read-only `trigger-types` catalog, installed per
-- tenant by the loader. A definition, a trigger and the schemas are checked by the `flows` and
-- `flow-tools` hooks, never by a CHECK, so the server keeps one copy of the flow language.
CREATE TABLE trigger_type (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    key text NOT NULL CHECK (char_length(key) BETWEEN 1 AND 50),
    display_name text NOT NULL,
    description text NOT NULL,
    config_schema jsonb NOT NULL CHECK (jsonb_typeof(config_schema) = 'object'),
    requires_run_as boolean NOT NULL DEFAULT false,
    run_state jsonb NOT NULL CHECK (jsonb_typeof(run_state) = 'object'),
    since text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, key)
);
ALTER TABLE trigger_type ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY trigger_type FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON trigger_type FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE flow (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 63),
    display_name text NOT NULL,
    description text,
    active boolean NOT NULL DEFAULT false,
    trigger jsonb NOT NULL CHECK (jsonb_typeof(trigger) = 'object'),
    input_schema jsonb,
    output_schema jsonb,
    definition jsonb NOT NULL CHECK (jsonb_typeof(definition) = 'object'),
    run_as text,
    step_logging text NOT NULL DEFAULT 'full',
    timeout_seconds integer CHECK (timeout_seconds >= 1),
    retention_days integer CHECK (retention_days BETWEEN 1 AND 3650),
    layout jsonb,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);
CREATE INDEX flow_run_as ON flow (tenant_id, run_as) WHERE run_as IS NOT NULL;
ALTER TABLE flow ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY flow FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON flow FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE flow_tool (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    key text NOT NULL CHECK (char_length(key) BETWEEN 1 AND 100),
    display_name text NOT NULL,
    description text,
    category text,
    kind text NOT NULL,
    input_schema jsonb,
    output_schema jsonb,
    errors jsonb,
    trigger_types jsonb,
    timeout_seconds integer CHECK (timeout_seconds >= 1),
    max_timeout_seconds integer CHECK (max_timeout_seconds >= 1),
    retry jsonb,
    idempotent boolean NOT NULL DEFAULT false,
    config_editor text,
    flow text,
    since text,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, key)
);
ALTER TABLE flow_tool ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY flow_tool FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON flow_tool FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
