-- Kn-dev spec p11/02 A: saved reports, their folders, shares and runs, and a background run's
-- result.
CREATE TABLE report_folder (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100),
    display_name text NOT NULL,
    parent_id uuid,
    sort_order integer NOT NULL DEFAULT 0,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name),
    FOREIGN KEY (tenant_id, parent_id) REFERENCES report_folder (tenant_id, id) ON DELETE RESTRICT
);

-- `owner_id` decides both whose a report is and whether it is configuration (R3). Removing the
-- user row takes the report with it; a person who leaves is anonymized, not removed (R16).
CREATE TABLE report (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100),
    display_name text NOT NULL,
    description text,
    folder_id uuid,
    definition jsonb NOT NULL,
    owner_id uuid,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    -- A folder only sorts, so its delete empties the reference, on an owned report too (R5).
    FOREIGN KEY (tenant_id, folder_id) REFERENCES report_folder (tenant_id, id) ON DELETE SET NULL (folder_id),
    FOREIGN KEY (tenant_id, owner_id) REFERENCES platform_user (tenant_id, id) ON DELETE CASCADE
);
-- R1: a name is unique among its owner's reports, and among the workspace's.
CREATE UNIQUE INDEX report_name ON report (tenant_id, owner_id, name) NULLS NOT DISTINCT;
CREATE INDEX report_folder_of ON report (tenant_id, folder_id) WHERE folder_id IS NOT NULL;

-- R6. `owner_id` copies the report's owner, so the row is its owner's in every check that asks.
CREATE TABLE report_share (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    report_id uuid NOT NULL,
    user_id uuid,
    profile_id uuid,
    -- Whom it is shared with, not where the row sits, so not `org_node_id`.
    node_id uuid,
    include_below boolean NOT NULL DEFAULT false,
    access text NOT NULL DEFAULT 'open' CHECK (access IN ('open', 'edit')),
    owner_id uuid NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    CHECK (num_nonnulls(user_id, profile_id, node_id) = 1),
    CHECK (node_id IS NOT NULL OR NOT include_below),
    UNIQUE (tenant_id, id),
    UNIQUE NULLS NOT DISTINCT (tenant_id, report_id, user_id, profile_id, node_id),
    FOREIGN KEY (tenant_id, report_id) REFERENCES report (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, user_id) REFERENCES platform_user (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, profile_id) REFERENCES profile (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, node_id) REFERENCES org_node (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, owner_id) REFERENCES platform_user (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX report_share_user ON report_share (tenant_id, user_id) WHERE user_id IS NOT NULL;
CREATE INDEX report_share_owner ON report_share (tenant_id, owner_id);

-- R7: who ran what, when, and how it ended. No figure.
CREATE TABLE report_run (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    report_id uuid NOT NULL,
    user_id uuid NOT NULL,
    mode text NOT NULL CHECK (mode IN ('live', 'background')),
    status text NOT NULL
        CHECK (status IN ('queued', 'running', 'completed', 'timedOut', 'failed', 'cancelled')),
    parameters jsonb NOT NULL DEFAULT '{}',
    started_at timestamptz,
    duration_ms integer,
    datasets jsonb NOT NULL DEFAULT '[]',
    definition_hash text NOT NULL CHECK (char_length(definition_hash) = 64),
    result_until timestamptz,
    -- What a background run needs to run as its person again (R27): never served.
    request jsonb,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, report_id) REFERENCES report (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, user_id) REFERENCES platform_user (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX report_run_user ON report_run (tenant_id, user_id, report_id, created_at DESC);
CREATE INDEX report_run_old ON report_run (tenant_id, created_at);
CREATE INDEX report_run_active ON report_run (tenant_id, user_id)
    WHERE mode = 'background' AND status IN ('queued', 'running');

-- R28: a background run's result, sealed under the tenant's data key of purpose `documents`, and
-- the access it was built with.
CREATE TABLE report_run_result (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    result bytea NOT NULL CHECK (octet_length(result) >= 47),
    fingerprint bytea NOT NULL CHECK (octet_length(fingerprint) = 32),
    expires_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, id) REFERENCES report_run (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX report_run_result_old ON report_run_result (tenant_id, expires_at);

-- The policies. A binding below the root writes owned rows only (R10, kn-db
-- `policy::root_write_policies`); a folder is written at the root.
DO $$
DECLARE
    t text;
    rule text;
BEGIN
    FOREACH t IN ARRAY ARRAY['report_folder', 'report', 'report_share', 'report_run', 'report_run_result'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', t);
        EXECUTE format($p$CREATE POLICY tenant_isolation ON %I FOR ALL
            USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
            WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))$p$, t);
    END LOOP;
    FOR t, rule IN
        SELECT * FROM (VALUES ('report_folder', 'false'), ('report', '(owner_id IS NOT NULL)'),
            ('report_share', '(owner_id IS NOT NULL)'), ('report_run', '(user_id IS NOT NULL)')) AS r
    LOOP
        EXECUTE format('CREATE POLICY org_root_write_insert ON %I AS RESTRICTIVE FOR INSERT TO SESSION_USER WITH CHECK (%s)', t, rule);
        EXECUTE format('CREATE POLICY org_root_write_update ON %I AS RESTRICTIVE FOR UPDATE TO SESSION_USER USING (%s) WITH CHECK (%s)', t, rule, rule);
        EXECUTE format('CREATE POLICY org_root_write_delete ON %I AS RESTRICTIVE FOR DELETE TO SESSION_USER USING (%s)', t, rule);
    END LOOP;
END $$;
