-- Kn-dev spec p10/19 R17, R18: a tenant's own audit types, `custom.<segment>(.<segment>)*`.
-- A custom type never joins the static `kn_audit` catalog (no registry here, rule 3): the audit
-- writer reads this row by (tenant, name) in the transaction that stores an event of the type, and
-- `POST /api/audit-records` validates `details` against `details_schema`.
CREATE TABLE audit_custom_type (
    id uuid NOT NULL,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (length(name) <= 120 AND name ~ '^custom(\.[a-z][a-z0-9-]{0,31})+$'),
    category text NOT NULL CHECK (category IN ('custom', 'touch')),
    severity text NOT NULL DEFAULT 'info' CHECK (severity IN ('info', 'warning')),
    retention_class text NOT NULL DEFAULT 'default' CHECK (retention_class IN ('default', 'touch')),
    details_schema jsonb NOT NULL DEFAULT '{"type": "object"}'::jsonb,
    description text,
    created_by uuid,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, name)
);

ALTER TABLE audit_custom_type ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY audit_custom_type FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON audit_custom_type FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(),
        NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(),
        NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

-- R11 (a): `profiles.touchMode` marks every record write by the profile's holders as a touch.
ALTER TABLE profile ADD COLUMN touch_mode text NOT NULL DEFAULT 'none'
    CHECK (touch_mode IN ('none', 'writes', 'reads-and-writes'));

-- R20: `audit-events.redacted`, the flag a reader sees; the members are `redacted`.
ALTER TABLE audit_event ADD COLUMN redacted_any boolean GENERATED ALWAYS AS (cardinality(redacted) > 0) STORED;
