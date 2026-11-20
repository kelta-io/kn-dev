-- Kn-dev spec p6/03: sandboxes.
--
-- `sandbox` is the parent's `sandboxes` collection (read-only to the records API): one row per
-- sandbox, never deleted, its name unique in the tenant across every status (R7). Only the
-- sandbox routes and the two job handlers write it, as the platform writer `sandboxes`.
-- `sandbox_tenant_id` and `admin_user_id` name the sandbox tenant and the owner's user there:
-- text, served as attributes, never a foreign key into another tenant. `run_token` and
-- `initiator` are server-only (B5): a run acts only on a row in its route's status that holds
-- its token.
--
-- `setting_definition.sandbox_inherit` (C4): a sandbox's tenant-scope value of a flagged
-- definition follows its parent's.
--
-- `config_apply.origin` (→ Owner): `sandbox-owner` on a sandbox copy, written as the owner's
-- sandbox user for the owner's parent session; NULL on every other apply. `request_id` of a
-- create's copy is its provision run's id (N3).

CREATE TABLE sandbox (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (
        char_length(name) BETWEEN 2 AND 61
        AND name ~ '^[a-z][a-z0-9-]*[a-z0-9]$'
        AND position('--' IN name) = 0
    ),
    description text CHECK (char_length(description) <= 500),
    slug text NOT NULL CHECK (char_length(slug) <= 63),
    sandbox_tenant_id text NOT NULL,
    copy_config boolean NOT NULL DEFAULT true,
    status text NOT NULL CHECK (status IN ('PROVISIONING', 'ACTIVE', 'FAILED', 'ARCHIVING', 'ARCHIVED')),
    failure jsonb,
    requested_by_id uuid NOT NULL,
    admin_user_id text,
    last_applied_at timestamptz,
    last_apply_id text,
    archived_at timestamptz,
    archived_by_id uuid,
    run_token text,
    initiator jsonb,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);
CREATE INDEX sandbox_created ON sandbox (tenant_id, created_at DESC, id DESC);

ALTER TABLE sandbox ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY sandbox FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON sandbox FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

ALTER TABLE setting_definition ADD COLUMN sandbox_inherit boolean NOT NULL DEFAULT false;

ALTER TABLE config_apply ADD COLUMN origin text CHECK (origin IN ('sandbox-owner'));

CREATE INDEX tenant_parent ON tenant (parent_tenant_id) WHERE parent_tenant_id IS NOT NULL;
