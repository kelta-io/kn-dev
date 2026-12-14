-- Kelta Next core schema 0160 (kn-dev spec p9/12, node lifecycle): templates, offboardings, the
-- export, the purge's ledger and tombstones.
--
-- Tenant tables (forced `tenant_isolation`, spec p9/01 C6's form). Every one is read and written
-- at the root only: the three collections are `treeScope: root` (kn-core `testing`'s automatic
-- exception), the two others are listed in `tree_scope_exceptions`.
--
-- - `org_node_template` is the `org-node-templates` config type (R1): a node type, node values
--   (`settings`, kn-protocol org-node-template-settings.v1) and seed records (`seed`,
--   org-node-template-seed.v1), checked by the pipeline. `node_type` names an `org_node_type`
--   (the composite foreign key, as `org_node` has); `admin_profile` names a profile by its
--   natural key, guarded by the reference guard (G2), not by a key.
-- - `org_node_offboarding` is the `org-node-offboardings` data collection (R22–R29): one row per
--   offboarding, kept after it ends. `org_node_id` has no foreign key: the purge deletes the node
--   and the row must still name it (R53). One live offboarding per node (the partial unique
--   index; `PURGED` and `CANCELLED` are over). The requester and the confirmer are users, who are
--   never deleted (p1/06: anonymized instead).
-- - `org_node.offboarding_id` marks the node an offboarding started at (R24); the subtree below
--   it is frozen through the closure. Cleared by a cancel; the purge deletes the node.
-- - `org_node_export_part` holds an offboarding's export (R32): part `n` is a gzip of NDJSON rows
--   or a stored PDF, and part 0 is the manifest itself, in RFC 8785 form, whose `sha256` confirms
--   the purge (R39). Deleted with the export (R37), never with the offboarding row.
-- - `org_node_purged_record` is the purge's ledger (R43, R47): every record the purge erased,
--   by collection, so `records.erased` can name them when the export is erased. Deleted with the
--   export.
-- - `org_node_tombstone` is the `org-node-tombstones` log (R53): a purged node's id (the row's
--   own id, so no id is reused), its parent, type, `externalKey` and depth. Never its name.

CREATE TABLE org_node_template (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (name ~ '^[a-z][a-z0-9-]{0,62}$'),
    display_name text NOT NULL CHECK (char_length(display_name) BETWEEN 1 AND 100),
    description text CHECK (char_length(description) <= 500),
    node_type text NOT NULL,
    settings jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(settings) = 'object'),
    admin_profile text CHECK (char_length(admin_profile) BETWEEN 1 AND 100),
    seed jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(seed) = 'array'),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    CONSTRAINT org_node_template_tenant_id_name_key UNIQUE (tenant_id, name),
    FOREIGN KEY (tenant_id, node_type) REFERENCES org_node_type (tenant_id, name) ON DELETE RESTRICT
);
CREATE INDEX org_node_template_created ON org_node_template (tenant_id, created_at DESC, id DESC);

CREATE TABLE org_node_offboarding (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    org_node_id uuid NOT NULL,
    status text NOT NULL CHECK (status IN ('EXPORTING', 'EXPORT_FAILED', 'EXPORTED', 'PURGE_SCHEDULED',
        'PURGING', 'PURGE_BLOCKED', 'PURGED', 'CANCELLED')),
    node_count integer NOT NULL CHECK (node_count >= 1),
    counts jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(counts) = 'object'),
    error_code text CHECK (error_code IN ('EXPORT_BUSY', 'EXPORT_TOO_LARGE', 'ORG_CONTEXT_ENDED', 'EXPORT_ERROR')),
    blockers jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(blockers) = 'array'),
    requested_by uuid NOT NULL,
    confirmed_by uuid,
    not_before timestamptz,
    export_ready_at timestamptz,
    export_expires_at timestamptz,
    export_erased_at timestamptz,
    confirmed_at timestamptz,
    purge_started_at timestamptz,
    purged_at timestamptz,
    cancelled_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    CHECK ((status = 'EXPORT_FAILED') = (error_code IS NOT NULL)),
    CHECK ((confirmed_by IS NULL) = (confirmed_at IS NULL)),
    CHECK (status <> 'PURGE_SCHEDULED' OR not_before IS NOT NULL)
);
CREATE INDEX org_node_offboarding_created ON org_node_offboarding (tenant_id, created_at DESC, id DESC);
CREATE UNIQUE INDEX uq_org_node_offboarding_live ON org_node_offboarding (tenant_id, org_node_id)
    WHERE status NOT IN ('PURGED', 'CANCELLED');
CREATE INDEX ix_org_node_offboarding_due ON org_node_offboarding (tenant_id, status, not_before);

ALTER TABLE org_node ADD COLUMN offboarding_id uuid;
ALTER TABLE org_node ADD CONSTRAINT org_node_offboarding_fkey
    FOREIGN KEY (tenant_id, offboarding_id) REFERENCES org_node_offboarding (tenant_id, id);
CREATE INDEX ix_org_node_offboarding ON org_node (tenant_id) WHERE offboarding_id IS NOT NULL;

CREATE TABLE org_node_export_part (
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    offboarding_id uuid NOT NULL,
    n integer NOT NULL CHECK (n >= 0),
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 200),
    kind text NOT NULL CHECK (kind IN ('manifest', 'nodes', 'records', 'versions', 'assignments', 'users',
        'settings', 'files', 'documents')),
    media_type text NOT NULL CHECK (media_type IN ('application/json', 'application/gzip', 'application/pdf')),
    bytes bytea NOT NULL,
    sha256 text NOT NULL CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    rows bigint NOT NULL CHECK (rows >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, offboarding_id, n),
    CHECK ((n = 0) = (kind = 'manifest')),
    CHECK ((kind = 'manifest') = (media_type = 'application/json')),
    FOREIGN KEY (tenant_id, offboarding_id) REFERENCES org_node_offboarding (tenant_id, id) ON DELETE CASCADE
);

CREATE TABLE org_node_purged_record (
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    offboarding_id uuid NOT NULL,
    collection text NOT NULL CHECK (char_length(collection) BETWEEN 1 AND 63),
    record_id uuid NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, offboarding_id, collection, record_id),
    FOREIGN KEY (tenant_id, offboarding_id) REFERENCES org_node_offboarding (tenant_id, id) ON DELETE CASCADE
);

CREATE TABLE org_node_tombstone (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    parent_id text CHECK (parent_id ~ '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'),
    node_type text NOT NULL CHECK (char_length(node_type) BETWEEN 1 AND 63),
    external_key text CHECK (char_length(external_key) BETWEEN 1 AND 200),
    depth integer NOT NULL CHECK (depth >= 1),
    offboarding_id uuid NOT NULL,
    purged_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, offboarding_id) REFERENCES org_node_offboarding (tenant_id, id) ON DELETE RESTRICT
);
CREATE INDEX org_node_tombstone_created ON org_node_tombstone (tenant_id, created_at DESC, id DESC);
CREATE INDEX ix_org_node_tombstone_offboarding ON org_node_tombstone (tenant_id, offboarding_id);

ALTER TABLE org_node_template ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY org_node_template FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON org_node_template FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

ALTER TABLE org_node_offboarding ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY org_node_offboarding FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON org_node_offboarding FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

ALTER TABLE org_node_export_part ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY org_node_export_part FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON org_node_export_part FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

ALTER TABLE org_node_purged_record ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY org_node_purged_record FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON org_node_purged_record FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

ALTER TABLE org_node_tombstone ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY org_node_tombstone FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON org_node_tombstone FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
