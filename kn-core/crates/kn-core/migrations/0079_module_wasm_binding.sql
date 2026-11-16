-- Kelta Next core schema 0079 (kn-dev spec p4/11): a module's wasm hooks and validators.
--
-- `module_wasm_binding` holds one row per (install, capability, collection) of an install that
-- runs (C21's `active` or `pending`): a `hooks[]` or `validators[]` entry of its manifest, bound
-- to one user collection by name, or to `*`, every user collection of the tenant. Only the wasm
-- contributor writes it, in the apply's or the change's `TenantTx`: install, upgrade and enable
-- replace the install's rows, disable, a failed settle and uninstall delete them (and the
-- install's `ON DELETE CASCADE` would). The same transaction bumps the `current_version` of every
-- user collection the rows bind, so a write on a stale pod retries (spec p1/08 C21).
--
-- A user collection's definition is read with its rows (`core_storage::definition`), as it is
-- read with its validation rules (spec p2/26). `version_id` is the stored version the code is
-- read from (the tenant's own `tenant_module_version`, or the registry's `module_version`);
-- `sha256` pins the code's bytes, and every load recomputes it. `spec` is the capability as the
-- manifest declares it (events or operations, order, failure policy, fields, reads, writes,
-- timeout and the component's limits): data the bindings read, never SQL.
--
-- `data_record_version.module_changes` (C19) is the fields each hook set on a version, with the
-- install's service principal: `[{principal, fields}]`, NULL when no hook set a field.

CREATE TABLE module_wasm_binding (
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    tenant_module_id uuid NOT NULL,
    kind text NOT NULL CHECK (kind IN ('hook', 'validator')),
    key text NOT NULL CHECK (key ~ '^[a-z][a-z0-9-]{0,62}$'),
    collection text NOT NULL CHECK (char_length(collection) BETWEEN 1 AND 64),
    module_id text NOT NULL CHECK (module_id ~ '^[a-z][a-z0-9-]{1,62}$'),
    version text NOT NULL CHECK (char_length(version) BETWEEN 1 AND 64),
    version_id uuid NOT NULL,
    principal_id uuid NOT NULL,
    component text NOT NULL CHECK (char_length(component) BETWEEN 1 AND 64),
    path text NOT NULL CHECK (char_length(path) BETWEEN 1 AND 512),
    sha256 text NOT NULL CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    code_type text NOT NULL CHECK (code_type IN ('component', 'javascript')),
    run_order integer NOT NULL CHECK (run_order BETWEEN 0 AND 10000),
    spec jsonb NOT NULL CHECK (jsonb_typeof(spec) = 'object'),
    owner text NOT NULL CHECK (owner ~ '^module:[a-z][a-z0-9-]{1,62}@.{1,64}$'),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, tenant_module_id, kind, key, collection),
    FOREIGN KEY (tenant_id, tenant_module_id) REFERENCES tenant_module (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX module_wasm_binding_collection ON module_wasm_binding (tenant_id, collection);

ALTER TABLE module_wasm_binding ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY module_wasm_binding FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON module_wasm_binding FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
        NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
        NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

ALTER TABLE data_record_version
    ADD COLUMN module_changes jsonb CHECK (module_changes IS NULL OR jsonb_typeof(module_changes) = 'array');
