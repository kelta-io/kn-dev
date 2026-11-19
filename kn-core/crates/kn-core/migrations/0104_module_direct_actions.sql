-- Kelta Next core schema 0102 (kn-dev spec p5/16 C4, C6, C7): direct module action calls.
--
-- `profile.delegated_direct_actions` is a delegation profile's `delegatedDirectActions`
-- (`permissions.delegated.directActions`): the delegation side passes the permission check of
-- every direct action whose permission is `delegationGrantable`. It never enters the profile's
-- permissions. Only a delegation profile holds it.
--
-- `POST /api/module-action-calls` takes one request of two per-minute budgets, each in one
-- statement so replicas share the count: the install's (`modules.actions.max-direct-calls-per-
-- minute-per-install`, a column of 0074's `tenant_module_budget`) and the install and caller's
-- (`modules.actions.max-direct-calls-per-minute`, `tenant_module_caller_budget`, one row per
-- install and caller).
ALTER TABLE profile ADD COLUMN delegated_direct_actions boolean NOT NULL DEFAULT false;
ALTER TABLE profile ADD CONSTRAINT profile_direct_actions_are_delegated
    CHECK (NOT delegated_direct_actions OR delegation);

ALTER TABLE tenant_module_budget
    ADD COLUMN direct_calls integer NOT NULL DEFAULT 0 CHECK (direct_calls >= 0),
    ADD COLUMN direct_calls_started_at timestamptz NOT NULL DEFAULT now();

CREATE TABLE tenant_module_caller_budget (
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    tenant_module_id uuid NOT NULL,
    caller_id uuid NOT NULL,
    direct_calls integer NOT NULL DEFAULT 0 CHECK (direct_calls >= 0),
    direct_calls_started_at timestamptz NOT NULL DEFAULT now(),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, tenant_module_id, caller_id),
    FOREIGN KEY (tenant_id, tenant_module_id) REFERENCES tenant_module (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, caller_id) REFERENCES platform_user (tenant_id, id) ON DELETE CASCADE
);

CREATE INDEX ix_tenant_module_caller_budget_caller ON tenant_module_caller_budget (tenant_id, caller_id);

ALTER TABLE tenant_module_caller_budget ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY tenant_module_caller_budget FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON tenant_module_caller_budget FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
        NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
        NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
