-- P2/14: a durable tenant authorization revision. Not a public collection.
-- A locked row UPDATE serializes relevant transactions through commit. last_xid records
-- only whether this transaction has already bumped the row; it is never the generation.
CREATE TABLE authz_revision (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    revision bigint NOT NULL DEFAULT 0 CHECK (revision BETWEEN 0 AND 9007199254740991),
    last_xid xid8,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id),
    CHECK (id = tenant_id)
);
ALTER TABLE authz_revision ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY authz_revision FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON authz_revision FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

-- Initialize every existing tenant during upgrade. Tenant provisioning inserts its revision
-- before package effects run. Invoker privileges and ordinary forced RLS remain in force.
INSERT INTO authz_revision (id, tenant_id) SELECT id, id FROM tenant;
CREATE FUNCTION initialize_authz_revision() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO authz_revision (id, tenant_id) VALUES (NEW.id, NEW.id);
    RETURN NEW;
END
$$;
CREATE TRIGGER tenant_authz_revision AFTER INSERT ON tenant
    FOR EACH ROW EXECUTE FUNCTION initialize_authz_revision();
