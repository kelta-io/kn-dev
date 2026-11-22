-- Kn-dev spec p6/10: API calls from flows.
--
-- `egress_host` is the `egress-hosts` config type (C2): the outside hosts a tenant's flows may
-- call, one DNS name and port each. `api` is the `apis` config type (C1): a base URL on an approved
-- host, an optional credential bound to that base URL, and its operations (Annex A). Each
-- operation is a derived `flow_tool` row of kind `api-operation` (C3), written by core with its
-- item; `flow_tool.api` and `flow_tool.operation` name it, and the row goes with its item.
--
-- `api_call_budget` counts a tenant's calls in a fixed one-minute window (C13), one row per
-- tenant under its lock, the pattern of the credential-test budget (spec p3/05 C15), so every pod
-- shares it.

CREATE TABLE egress_host (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    host text NOT NULL CHECK (char_length(host) BETWEEN 1 AND 253 AND host = lower(host)),
    port integer NOT NULL DEFAULT 443 CHECK (port BETWEEN 1 AND 65535),
    description text CHECK (char_length(description) <= 1000),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, host)
);

CREATE TABLE api (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (name ~ '^[a-z][a-z0-9-]{0,39}$'),
    display_name text NOT NULL CHECK (char_length(display_name) BETWEEN 1 AND 100),
    description text CHECK (char_length(description) <= 1000),
    base_url text NOT NULL CHECK (char_length(base_url) BETWEEN 1 AND 2000 AND base_url LIKE 'https://%'),
    credential text CHECK (char_length(credential) <= 100),
    timeout_seconds integer CHECK (timeout_seconds >= 1),
    operations jsonb NOT NULL CHECK (jsonb_typeof(operations) = 'array'),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);

CREATE TABLE api_call_budget (
    tenant_id uuid PRIMARY KEY REFERENCES tenant (id) ON DELETE RESTRICT,
    calls integer NOT NULL DEFAULT 0 CHECK (calls >= 0),
    window_started_at timestamptz NOT NULL DEFAULT now(),
    created_at timestamptz NOT NULL DEFAULT now()
);

DO $$
DECLARE
    name text;
BEGIN
    FOREACH name IN ARRAY ARRAY['egress_host', 'api', 'api_call_budget'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', name);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', name);
        EXECUTE format($p$CREATE POLICY tenant_isolation ON %I FOR ALL
            USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
            WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))$p$, name);
    END LOOP;
END $$;

ALTER TABLE flow_tool ADD COLUMN api text CHECK (api ~ '^[a-z][a-z0-9-]{0,39}$');
ALTER TABLE flow_tool ADD COLUMN operation text CHECK (operation ~ '^[a-z][a-z0-9-]{0,49}$');
ALTER TABLE flow_tool ADD CONSTRAINT flow_tool_api_operation
    CHECK ((kind = 'api-operation') = (api IS NOT NULL AND operation IS NOT NULL)
           AND (api IS NULL) = (operation IS NULL));

-- C9, C13: what a task visit carries across its attempts. `key_attempt` is the attempt whose
-- `Idempotency-Key` the next attempt of an api tool repeats (1 on a new visit; the new attempt's
-- number after a definite answer). `deferrals` counts how often the call budget re-queued the
-- visit's step. Both are reset when the run enters a state.
ALTER TABLE flow_run ADD COLUMN key_attempt integer NOT NULL DEFAULT 1 CHECK (key_attempt >= 1);
ALTER TABLE flow_run ADD COLUMN deferrals integer NOT NULL DEFAULT 0 CHECK (deferrals >= 0);
