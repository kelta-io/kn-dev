-- Kelta Next core schema 0270 (kn-dev spec p10/01): `lifecycle` is the `lifecycles` config type,
-- one row per state machine; `record_transition` is the `record-transitions` collection, the
-- append-only stage history the transition engine writes in the firing's own transaction.
CREATE TABLE lifecycle (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100),
    display_name text,
    description text,
    active boolean NOT NULL DEFAULT true,
    collection_name text NOT NULL,
    field_name text NOT NULL,
    initial_state text NOT NULL,
    create_states jsonb,
    states jsonb NOT NULL,
    transitions jsonb NOT NULL DEFAULT '[]'::jsonb,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);
CREATE INDEX lifecycle_collection ON lifecycle (tenant_id, collection_name) WHERE active;
ALTER TABLE lifecycle ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY lifecycle FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON lifecycle FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

CREATE TABLE record_transition (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    org_node_id uuid NOT NULL,
    collection_name text NOT NULL,
    record_id uuid NOT NULL,
    lifecycle text NOT NULL,
    transition text,
    from_state text,
    to_state text NOT NULL,
    reason text,
    effective_date date,
    record_version integer,
    change_source text NOT NULL,
    actor_id uuid,
    flow_run_id uuid,
    approval_request_id uuid,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id)
);
-- The history of one record, newest first (R28), and the retention job's age scan (R27).
CREATE INDEX record_transition_record ON record_transition (tenant_id, collection_name, record_id, created_at DESC, id);
CREATE INDEX record_transition_age ON record_transition (tenant_id, created_at, id);
CREATE INDEX no_record_transition ON record_transition (tenant_id, org_node_id, created_at, id);
ALTER TABLE record_transition ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY record_transition FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON record_transition FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
CREATE POLICY org_node_reach ON public.record_transition AS RESTRICTIVE FOR ALL TO SESSION_USER
    USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)))
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_insert ON public.record_transition AS RESTRICTIVE FOR INSERT TO kn_org_root
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_update ON public.record_transition AS RESTRICTIVE FOR UPDATE TO kn_org_root
    USING (true) WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));


-- Kn-dev spec p10/01 R22: the transition each outcome of an approval process fires.
ALTER TABLE approval_process
    ADD COLUMN outcome_transitions jsonb CHECK (outcome_transitions IS NULL OR jsonb_typeof(outcome_transitions) = 'object');
