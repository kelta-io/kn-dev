-- Kelta Next core schema 0119 (kn-dev spec p8/06): admin reads and operation plans.

-- R3: whether a module may use the permission for a caller on reads only
-- (`permissions.delegated.readOnlySystem`). Each decision filters a delegation profile's
-- read-only grants by it, as `delegation_grantable` filters its grants.
ALTER TABLE permission ADD COLUMN delegation_readable boolean NOT NULL DEFAULT false;

-- R3: a delegation profile's read-only system permissions, as a JSON array of names. Kept apart
-- from `profile_system_permission`, which every grant reader treats as a full grant. Only a
-- delegation profile holds any.
ALTER TABLE profile ADD COLUMN delegated_read_only_system jsonb;
ALTER TABLE profile ADD CONSTRAINT profile_read_only_system_is_delegated
    CHECK (delegated_read_only_system IS NULL OR delegation);
ALTER TABLE profile ADD CONSTRAINT profile_read_only_system_shape
    CHECK (delegated_read_only_system IS NULL OR (
        jsonb_typeof(delegated_read_only_system) = 'array'
        AND jsonb_array_length(delegated_read_only_system) BETWEEN 1 AND 16));

-- R9–R12: one plan-tier operation an agent drafted, waiting for its person. Not a system
-- collection: its writer is closed (core-plans). The body is the operation's request, which no
-- plan-tier operation lets carry a secret (R16).
CREATE TABLE operation_plan (
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    id uuid NOT NULL,
    operation text NOT NULL CHECK (length(operation) BETWEEN 1 AND 128),
    method text NOT NULL CHECK (method IN ('POST', 'PATCH', 'PUT', 'DELETE')),
    path_template text NOT NULL,
    parameters jsonb NOT NULL CHECK (jsonb_typeof(parameters) = 'object'),
    body jsonb,
    basis_kind text CHECK (basis_kind IN ('config', 'tenant-module')),
    basis_digest text CHECK (basis_digest ~ '^[0-9a-f]{64}$'),
    note text NOT NULL DEFAULT '' CHECK (length(note) <= 2000),
    request_digest text NOT NULL CHECK (request_digest ~ '^[0-9a-f]{64}$'),
    state text NOT NULL DEFAULT 'pending'
        CHECK (state IN ('pending', 'reserved', 'applied', 'failed', 'unknown', 'withdrawn', 'expired')),
    requested_by uuid NOT NULL,
    via uuid,
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL,
    reserved_at timestamptz,
    decided_at timestamptz,
    outcome_status integer CHECK (outcome_status BETWEEN 100 AND 599),
    outcome_error_codes jsonb CHECK (outcome_error_codes IS NULL OR jsonb_typeof(outcome_error_codes) = 'array'),
    PRIMARY KEY (tenant_id, id),
    CHECK ((basis_kind IS NULL) = (basis_digest IS NULL))
);
CREATE INDEX operation_plan_requester ON operation_plan (tenant_id, requested_by, state);
CREATE INDEX operation_plan_open ON operation_plan (tenant_id, state, expires_at)
    WHERE state IN ('pending', 'reserved');
ALTER TABLE operation_plan ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY operation_plan FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON operation_plan FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
