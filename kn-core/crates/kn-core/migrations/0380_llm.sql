-- Kelta Next core schema 0360 (kn-dev spec p10/12 R1, R3, R4, R17, R24, R31): the LLM step.
-- `llm_protocol` is the `llm-protocols` catalog, `llm_model` and `llm_prompt` the two config types,
-- `llm_call` the call log (one row per attempt, at the run's node), `llm_recording` the stored answers
-- replay serves, `llm_call_budget` the one-minute call window of a tenant (the pattern of
-- `api_call_budget`).
CREATE TABLE llm_protocol (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    key text NOT NULL CHECK (key ~ '^[a-z][a-z0-9-]*$'),
    display_name text NOT NULL,
    description text NOT NULL,
    request jsonb NOT NULL,
    response jsonb NOT NULL,
    supports_output_schema boolean NOT NULL DEFAULT false,
    finish_reasons jsonb NOT NULL,
    usage jsonb NOT NULL,
    since text,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, key)
);
ALTER TABLE llm_protocol ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY llm_protocol FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON llm_protocol FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

CREATE TABLE llm_model (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (name ~ '^[a-z][a-z0-9-]{0,39}$'),
    display_name text NOT NULL CHECK (char_length(display_name) BETWEEN 1 AND 100),
    description text CHECK (char_length(description) <= 1000),
    protocol text NOT NULL,
    base_url text NOT NULL CHECK (char_length(base_url) BETWEEN 1 AND 2000 AND base_url LIKE 'https://%'),
    model text NOT NULL CHECK (char_length(model) BETWEEN 1 AND 200),
    credential text NOT NULL CHECK (char_length(credential) <= 100),
    defaults jsonb,
    limits jsonb,
    pricing jsonb,
    timeout_seconds integer CHECK (timeout_seconds IS NULL OR timeout_seconds >= 1),
    active boolean NOT NULL DEFAULT true,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);
ALTER TABLE llm_model ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY llm_model FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON llm_model FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

CREATE TABLE llm_prompt (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (name ~ '^[a-z][a-z0-9-]{0,59}$'),
    version integer NOT NULL CHECK (version >= 1),
    description text CHECK (char_length(description) <= 1000),
    status text NOT NULL DEFAULT 'DRAFT' CHECK (status IN ('DRAFT', 'PUBLISHED', 'RETIRED')),
    system text,
    user_template text NOT NULL,
    variables jsonb,
    output_schema jsonb,
    model text,
    parameters jsonb,
    review_required boolean NOT NULL DEFAULT false,
    change_note text CHECK (char_length(change_note) <= 1000),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name, version)
);
ALTER TABLE llm_prompt ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY llm_prompt FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON llm_prompt FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

CREATE TABLE llm_call (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    org_node_id uuid NOT NULL,
    status text NOT NULL,
    attempt integer NOT NULL DEFAULT 1,
    prompt_name text,
    prompt_version integer,
    model text,
    provider_model text,
    protocol text,
    request_hash text,
    response_hash text,
    input_tokens bigint,
    output_tokens bigint,
    usage_estimated boolean,
    cost text,
    currency text,
    latency_ms bigint,
    finish_reason text,
    error_name text,
    error_code text,
    provider_request_id text,
    replayed boolean NOT NULL DEFAULT false,
    queued_at timestamptz,
    finished_at timestamptz,
    input jsonb,
    output jsonb,
    step_name text,
    run_id uuid,
    flow_id uuid,
    actor_id uuid,
    review_id uuid,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id)
);
CREATE INDEX llm_call_run ON llm_call (tenant_id, run_id, created_at);
CREATE INDEX no_llm_call ON llm_call (tenant_id, org_node_id, created_at, id);
ALTER TABLE llm_call ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY llm_call FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON llm_call FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
CREATE POLICY org_node_reach ON public.llm_call AS RESTRICTIVE FOR ALL TO SESSION_USER
    USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)))
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_insert ON public.llm_call AS RESTRICTIVE FOR INSERT TO kn_org_root
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_update ON public.llm_call AS RESTRICTIVE FOR UPDATE TO kn_org_root
    USING (true) WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
-- The reach policies are rewritten to kn-db's `policy::tree_policies(Node { up: false })` text, as
-- migration 0302 does for the packaged `node` tables.
DO $reach$
DECLARE
 t text;
 reach_using constant text := $q$(org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)) OR org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c JOIN public.org_assignment_node x ON x.tenant_id = c.tenant_id AND x.node_id = c.ancestor_id WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND x.assignment_id = (SELECT NULLIF(current_setting('app.current_org_assignment', true), '')::uuid) AND (x.expires_at IS NULL OR x.expires_at > now()) AND NOT EXISTS (SELECT 1 FROM public.org_node_closure k JOIN public.org_node s ON s.tenant_id = k.tenant_id AND s.id = k.ancestor_id WHERE k.tenant_id = c.tenant_id AND k.descendant_id = x.node_id AND s.status = 'SUSPENDED')))$q$;
 reach_check constant text := $q$(EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id) OR org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c JOIN public.org_assignment_node x ON x.tenant_id = c.tenant_id AND x.node_id = c.ancestor_id WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND x.assignment_id = (SELECT NULLIF(current_setting('app.current_org_assignment', true), '')::uuid) AND x.access = 'write' AND (x.expires_at IS NULL OR x.expires_at > now()) AND NOT EXISTS (SELECT 1 FROM public.org_node_closure k JOIN public.org_node s ON s.tenant_id = k.tenant_id AND s.id = k.ancestor_id WHERE k.tenant_id = c.tenant_id AND k.descendant_id = x.node_id AND s.status = 'SUSPENDED')))$q$;
 write_using constant text := $q$(org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)) OR org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c JOIN public.org_assignment_node x ON x.tenant_id = c.tenant_id AND x.node_id = c.ancestor_id WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND x.assignment_id = (SELECT NULLIF(current_setting('app.current_org_assignment', true), '')::uuid) AND x.access = 'write' AND (x.expires_at IS NULL OR x.expires_at > now()) AND NOT EXISTS (SELECT 1 FROM public.org_node_closure k JOIN public.org_node s ON s.tenant_id = k.tenant_id AND s.id = k.ancestor_id WHERE k.tenant_id = c.tenant_id AND k.descendant_id = x.node_id AND s.status = 'SUSPENDED')))$q$;
BEGIN
 FOREACH t IN ARRAY ARRAY['llm_call'] LOOP
  EXECUTE format('ALTER POLICY org_node_reach ON public.%I USING (%s) WITH CHECK (%s)', t, reach_using, reach_check);
  EXECUTE format('CREATE POLICY org_node_reach_update ON public.%I AS RESTRICTIVE FOR UPDATE TO SESSION_USER USING (%s)', t, write_using);
  EXECUTE format('CREATE POLICY org_node_reach_delete ON public.%I AS RESTRICTIVE FOR DELETE TO SESSION_USER USING (%s)', t, write_using);
 END LOOP;
END $reach$;

CREATE TABLE llm_recording (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    request_hash text NOT NULL CHECK (request_hash ~ '^[0-9a-f]{64}$'),
    protocol text NOT NULL,
    provider_model text NOT NULL,
    prompt_name text,
    prompt_version integer,
    response text NOT NULL,
    usage jsonb,
    finish_reason text,
    source text NOT NULL DEFAULT 'IMPORTED' CHECK (source IN ('RECORDED', 'IMPORTED')),
    recorded_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, request_hash)
);
ALTER TABLE llm_recording ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY llm_recording FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON llm_recording FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

CREATE TABLE llm_call_budget (
    tenant_id uuid PRIMARY KEY REFERENCES tenant (id) ON DELETE RESTRICT,
    calls integer NOT NULL DEFAULT 0 CHECK (calls >= 0),
    window_started_at timestamptz NOT NULL DEFAULT now(),
    created_at timestamptz NOT NULL DEFAULT now()
);
ALTER TABLE llm_call_budget ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY llm_call_budget FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON llm_call_budget FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
