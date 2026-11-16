-- Quotas and tiers as settings (kn-dev spec p2/06).
--
-- A setting definition gains `quota` (the counter of a quota; NULL on every other setting).
-- Platform content gains the seed apply mode: a row a package seeds once is recorded `SEEDED`
-- and never written again (Seed content). Core's tiers become seed content, so a deployment
-- from Phase 1 keeps its four tiers and owns them. `quota_usage` holds the `period` counters.

ALTER TABLE setting_definition
    ADD COLUMN quota jsonb CHECK (quota IS NULL OR jsonb_typeof(quota) = 'object');

ALTER TABLE package_platform_resource
    DROP CONSTRAINT package_platform_resource_state_check,
    ADD CONSTRAINT package_platform_resource_state_check CHECK (state IN ('CURRENT', 'ORPHANED', 'SEEDED'));

UPDATE package_platform_resource SET state = 'SEEDED', updated_at = now()
WHERE package_key = 'core' AND resource_type = 'tiers';

-- Tenant table: a `period` quota's usage per tenant, key and UTC period (spec p2/06 → Usage).
-- Not a collection: no generic CRUD route reaches it; only core's QuotaMeter writes it.
CREATE TABLE quota_usage (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    key text NOT NULL CHECK (char_length(key) <= 128),
    period_start timestamptz NOT NULL,
    used bigint NOT NULL CHECK (used >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, key, period_start)
);

ALTER TABLE quota_usage ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY quota_usage FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON quota_usage FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
