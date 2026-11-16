-- Kelta Next core schema 0076 (kn-dev spec p4/06 C7): the routes a tenant's module installs serve.
--
-- One row per route of an install's `module-routes.json`: `definition` is the derived route
-- (kn-routes `module::compile`: id `module.<moduleId>.<key>`, owner `module:<moduleId>`, path
-- `/modules/<moduleId>…`, target kn-core), as the edge and core match it. Only the routes
-- contributor writes it, in the apply's `TenantTx`: install and upgrade replace the install's
-- rows, uninstall deletes them (and the install's `ON DELETE CASCADE` would). Enable, disable and
-- a notice settle write nothing here: the served set is the rows whose install's `status` is
-- `active`, read in one query joined to `tenant_module`.
--
-- A tenant table under the forced `tenant_isolation` policy (rule 4): an install is a tenant's,
-- so its routes never enter the platform table `edge_route`.

CREATE TABLE tenant_module_route (
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    tenant_module_id uuid NOT NULL,
    module_id text NOT NULL CHECK (module_id ~ '^[a-z][a-z0-9-]{1,62}$'),
    route_key text NOT NULL CHECK (route_key ~ '^[a-z][a-z0-9-]{0,55}$'),
    definition jsonb NOT NULL CHECK (jsonb_typeof(definition) = 'object'),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_module_id, route_key),
    FOREIGN KEY (tenant_id, tenant_module_id) REFERENCES tenant_module (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX tenant_module_route_tenant_module ON tenant_module_route (tenant_id, module_id);

ALTER TABLE tenant_module_route ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY tenant_module_route FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON tenant_module_route FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
        NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
        NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
