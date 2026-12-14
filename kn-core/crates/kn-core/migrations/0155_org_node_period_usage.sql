-- Kn-dev spec p9/11 R26: a `period` quota's usage per org node, beside the tenant's total in
-- `quota_usage`. The edge reports API calls per (tenant, node, UTC day); core records the
-- tenant's total as before and the node's row here, the root included. Counts and node ids only,
-- never a record's data (R12). Not a collection: no generic CRUD route reaches it.
CREATE TABLE org_node_period_usage (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    org_node_id uuid NOT NULL,
    key text NOT NULL CHECK (char_length(key) <= 128),
    period_start timestamptz NOT NULL,
    used bigint NOT NULL CHECK (used >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, org_node_id, key, period_start),
    FOREIGN KEY (tenant_id, org_node_id) REFERENCES org_node (tenant_id, id) ON DELETE CASCADE
);
-- `core.quota-usage.retention` sweeps it as it does `quota_usage` (spec p3/04 C4's age index).
CREATE INDEX org_node_period_usage_period ON org_node_period_usage (tenant_id, period_start, id);

ALTER TABLE org_node_period_usage ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY org_node_period_usage FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON org_node_period_usage FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
