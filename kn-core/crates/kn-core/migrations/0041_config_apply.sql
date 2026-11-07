-- Kelta Next core schema 0024 (spec p2/31): plan and apply. `config_apply` is the log collection
-- `config-applies`, one row per apply with a non-empty plan; the coordinator inserts it and no
-- generic route writes it. `config_plan_approval` is a person's approval of one plan digest: it
-- is not a collection, so no generic route reads or writes it, and only the approval route and
-- the apply that consumes it touch it. `record_version` gains the apply a history row belongs to
-- (C8), and setting definitions gain `guard` (R49).

ALTER TABLE setting_definition ADD COLUMN guard boolean NOT NULL DEFAULT false;

ALTER TABLE record_version DROP CONSTRAINT record_version_change_source_check;
ALTER TABLE record_version ADD CONSTRAINT record_version_change_source_check
    CHECK (change_source IN ('API', 'WORKFLOW', 'SYSTEM', 'IMPORT', 'APPLY'));
ALTER TABLE record_version ADD COLUMN apply_id uuid;

CREATE TABLE config_apply (
    id uuid NOT NULL,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    environment text NOT NULL,
    mode text NOT NULL CHECK (mode IN ('full', 'merge')),
    tree_digest text NOT NULL,
    plan_digest text NOT NULL,
    base_digest text NOT NULL,
    outcome text NOT NULL CHECK (outcome IN ('applied', 'failed')),
    error_code text,
    counts jsonb NOT NULL,
    destructive_count integer NOT NULL,
    self_lockout boolean NOT NULL DEFAULT false,
    actor_id uuid,
    approver_id uuid,
    request_id text,
    started_at timestamptz NOT NULL,
    finished_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    PRIMARY KEY (tenant_id, id)
);
CREATE INDEX config_apply_tenant_started ON config_apply (tenant_id, started_at DESC, id DESC);
ALTER TABLE config_apply ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY config_apply FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON config_apply FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE config_plan_approval (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    plan_digest text NOT NULL,
    approver_id uuid NOT NULL,
    expires_at timestamptz NOT NULL,
    consumed_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id)
);
-- One live approval of a digest per tenant; a consumed row never serves again.
CREATE UNIQUE INDEX config_plan_approval_live ON config_plan_approval (tenant_id, plan_digest)
    WHERE consumed_at IS NULL;
ALTER TABLE config_plan_approval ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY config_plan_approval FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON config_plan_approval FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
