-- Spec p3/15: the git connector.
--
-- `setting_definition.local` (C2): a local setting's values stay in their environment, in no
-- tree, export or plan.
--
-- `config_git_push` is the `config-git-pushes` log (C3): one save, `QUEUED` to `SUCCEEDED` or
-- `FAILED`, with the connection copied at the request (C4: the credential's id, name and binding,
-- the six settings) and whether a session or a personal access token asked (`via`: the assertion
-- names the user and `amr`, not the token, so a PAT push is re-admitted against the requester's
-- PATs, `config_git` → re-admission). One live push per tenant, held by the partial unique
-- index. Only the newest `config.git.pushes.keep` rows of a tenant are kept.
--
-- `config_git_save_branch` (C7): per tenant, destination and save branch, the head the connector
-- last set (`commit_sha`) and a commit it is about to set (`pending_sha`). Never pruned, not config.
--
-- `credential_read_window` (C12, spec p3/05 C19): one coalescing window of capability reads per
-- tenant credential, capability, consumer and principal (`user:<id>`, the actor of both its events,
-- or `system`). No foreign key: a window outlives its credential's delete, so its closed event is
-- still written.

ALTER TABLE setting_definition ADD COLUMN local boolean NOT NULL DEFAULT false;

CREATE TABLE config_git_push (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    title text CHECK (char_length(title) BETWEEN 1 AND 200),
    status text NOT NULL CHECK (status IN ('QUEUED', 'RUNNING', 'SUCCEEDED', 'FAILED')),
    outcome text CHECK (outcome IN ('COMMITTED', 'NO_CHANGES')),
    error_code text,
    environment text NOT NULL,
    credential_id uuid NOT NULL,
    credential_name text NOT NULL,
    api_base_url text NOT NULL,
    repository text NOT NULL,
    conn_branch text NOT NULL,
    conn_path text NOT NULL,
    conn_branch_prefix text NOT NULL,
    conn_allow_public boolean NOT NULL,
    via text NOT NULL CHECK (via IN ('session', 'pat')),
    base_branch text,
    base_commit text,
    branch text,
    commit_sha text,
    pull_request_number integer CHECK (pull_request_number >= 1),
    pull_request_url text,
    written integer CHECK (written >= 0),
    removed integer CHECK (removed >= 0),
    unchanged integer CHECK (unchanged >= 0),
    attempts integer NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    queued_at timestamptz NOT NULL,
    started_at timestamptz,
    content_sent_at timestamptz,
    finished_at timestamptz,
    requested_by_id uuid,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    CHECK ((status = 'SUCCEEDED') = (outcome IS NOT NULL)),
    CHECK ((status = 'FAILED') = (error_code IS NOT NULL))
);
CREATE UNIQUE INDEX config_git_push_live ON config_git_push (tenant_id) WHERE status IN ('QUEUED', 'RUNNING');
CREATE INDEX config_git_push_queued ON config_git_push (tenant_id, queued_at DESC, id DESC);

CREATE TABLE config_git_save_branch (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    api_base_url text NOT NULL,
    repository text NOT NULL,
    branch text NOT NULL,
    commit_sha text,
    pending_sha text,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, api_base_url, repository, branch)
);

CREATE TABLE credential_read_window (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    credential_id uuid NOT NULL,
    credential_name text NOT NULL,
    capability text NOT NULL,
    consumer text NOT NULL,
    principal text NOT NULL CHECK (principal ~ '^(user:[0-9a-f-]{36}|system)$'),
    opened_at timestamptz NOT NULL,
    ends_at timestamptz NOT NULL,
    first_event_id uuid NOT NULL,
    repeats bigint NOT NULL DEFAULT 0 CHECK (repeats >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, credential_id, capability, consumer, principal)
);
CREATE INDEX credential_read_window_ends ON credential_read_window (tenant_id, ends_at);

DO $$
DECLARE
    name text;
BEGIN
    FOREACH name IN ARRAY ARRAY['config_git_push', 'config_git_save_branch', 'credential_read_window'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', name);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', name);
        EXECUTE format($p$CREATE POLICY tenant_isolation ON %I FOR ALL
            USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
            WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))$p$, name);
    END LOOP;
END $$;
