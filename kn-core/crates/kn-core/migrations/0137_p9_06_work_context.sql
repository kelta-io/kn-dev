-- Kn-dev spec p9/06 R1–R9, R16, R22, R24: work carries a node context.
--
-- A queued job, a flow run and its steps and signals store the node they run at; a job and a run
-- also the assignment they act through and when that context was last seen alive (`bound_at`). A
-- row with no assignment sits at the root (R1's check). Nothing is in production, so existing rows
-- move to the root with `bound_at` = their `created_at` (R6).

-- R6: the queue (kn-jobs `sql/jobs.sql`).
ALTER TABLE job_queue
    ADD COLUMN org_node_id uuid,
    ADD COLUMN org_assignment_id uuid,
    ADD COLUMN bound_at timestamptz;
UPDATE job_queue SET org_node_id = tenant_id, bound_at = created_at;
ALTER TABLE job_queue
    ALTER COLUMN org_node_id SET NOT NULL,
    ALTER COLUMN bound_at SET NOT NULL,
    ADD CONSTRAINT job_queue_context_check CHECK (org_assignment_id IS NOT NULL OR org_node_id = tenant_id);
ALTER TABLE job_queue_dead
    ADD COLUMN org_node_id uuid,
    ADD COLUMN org_assignment_id uuid,
    ADD COLUMN bound_at timestamptz;
UPDATE job_queue_dead SET org_node_id = tenant_id, bound_at = created_at;
ALTER TABLE job_queue_dead
    ALTER COLUMN org_node_id SET NOT NULL,
    ALTER COLUMN bound_at SET NOT NULL,
    ADD CONSTRAINT job_queue_dead_context_check CHECK (org_assignment_id IS NOT NULL OR org_node_id = tenant_id);

-- R9, R24: a run's context, and the fan-out tick that started it.
ALTER TABLE flow_run
    ADD COLUMN org_node_id uuid,
    ADD COLUMN org_assignment_id uuid,
    ADD COLUMN bound_at timestamptz,
    ADD COLUMN fan_out_job_run_id uuid;
UPDATE flow_run SET org_node_id = tenant_id, bound_at = created_at;
ALTER TABLE flow_run
    ALTER COLUMN org_node_id SET NOT NULL,
    ALTER COLUMN bound_at SET NOT NULL,
    ADD CONSTRAINT flow_run_context_check CHECK (org_assignment_id IS NOT NULL OR org_node_id = tenant_id);
CREATE UNIQUE INDEX flow_run_fan_out ON flow_run (tenant_id, fan_out_job_run_id, org_node_id)
    WHERE fan_out_job_run_id IS NOT NULL;
CREATE INDEX no_flow_run ON flow_run (tenant_id, org_node_id, created_at, id);
CREATE POLICY org_node_reach ON public.flow_run AS RESTRICTIVE FOR ALL TO SESSION_USER
    USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)))
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_insert ON public.flow_run AS RESTRICTIVE FOR INSERT TO kn_org_root
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_update ON public.flow_run AS RESTRICTIVE FOR UPDATE TO kn_org_root
    USING (true) WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));

-- R9: a step and a signal sit at their run's node (the run's node never changes). No key to
-- `org_node`: a finished run outlives its node (R63 blocks a delete only for unfinished work), and
-- a hop names a deleted node `node-deleted` (R3 (a)).
ALTER TABLE flow_run_step ADD COLUMN org_node_id uuid;
UPDATE flow_run_step s SET org_node_id = r.org_node_id
    FROM flow_run r WHERE r.tenant_id = s.tenant_id AND r.id = s.run_id;
UPDATE flow_run_step SET org_node_id = tenant_id WHERE org_node_id IS NULL;
ALTER TABLE flow_run_step ALTER COLUMN org_node_id SET NOT NULL;
CREATE INDEX no_flow_run_step ON flow_run_step (tenant_id, org_node_id, created_at, id);
CREATE POLICY org_node_reach ON public.flow_run_step AS RESTRICTIVE FOR ALL TO SESSION_USER
    USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)))
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_insert ON public.flow_run_step AS RESTRICTIVE FOR INSERT TO kn_org_root
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_update ON public.flow_run_step AS RESTRICTIVE FOR UPDATE TO kn_org_root
    USING (true) WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));

ALTER TABLE flow_signal ADD COLUMN org_node_id uuid;
UPDATE flow_signal s SET org_node_id = r.org_node_id
    FROM flow_run r WHERE r.tenant_id = s.tenant_id AND r.id = s.run_id;
UPDATE flow_signal SET org_node_id = tenant_id WHERE org_node_id IS NULL;
ALTER TABLE flow_signal ALTER COLUMN org_node_id SET NOT NULL;
CREATE INDEX no_flow_signal ON flow_signal (tenant_id, org_node_id, created_at, id);
CREATE POLICY org_node_reach ON public.flow_signal AS RESTRICTIVE FOR ALL TO SESSION_USER
    USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)))
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_insert ON public.flow_signal AS RESTRICTIVE FOR INSERT TO kn_org_root
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_update ON public.flow_signal AS RESTRICTIVE FOR UPDATE TO kn_org_root
    USING (true) WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));

-- R9: the three collections are node-scoped (their package definitions say so too).
UPDATE collection SET tree_scope = 'node', tree_reads = 'down'
    WHERE system_collection IS TRUE AND name IN ('flow-runs', 'flow-run-steps', 'flow-signals');

-- R16: where a record-, event- or schedule-triggered run of a flow binds.
ALTER TABLE flow ADD COLUMN run_at text NOT NULL DEFAULT 'trigger'
    CONSTRAINT flow_run_at_check CHECK (run_at IN ('trigger', 'root'));

-- R22: a schedule's fan-out over the nodes of a type, and which job types take one. The type is
-- named like a node's `node_type`; its delete is refused by the `org-node-types` delete guard
-- (`409 IN_USE`), as for the nodes of the type, so no key column is added.
ALTER TABLE scheduled_job ADD COLUMN fan_out jsonb
    CONSTRAINT scheduled_job_fan_out_check CHECK (fan_out IS NULL OR jsonb_typeof(fan_out -> 'nodeType') = 'string');
CREATE INDEX ix_scheduled_job_fan_out ON scheduled_job (tenant_id, (fan_out ->> 'nodeType')) WHERE fan_out IS NOT NULL;
ALTER TABLE job_type ADD COLUMN fan_out boolean NOT NULL DEFAULT false;

-- R3: a hop of work acting through an assignment above its node reads that assignment's row.
-- `org_assignment`'s read policy (kn-dev spec p9/07 R14) gains the binding's own assignment
-- (`id = app.current_org_assignment`, set by kn-db for a binding below the root that names its
-- assignment, `NodeBinding::assigned`). Every write keeps the reach. kn-core's
-- `schema::tests::org_assignment_policies_are_rendered` compares this text with kn-db's
-- `policy::bound_user_tree_policies`.
DROP POLICY org_node_reach ON public.org_assignment;
CREATE POLICY org_node_reach ON public.org_assignment AS RESTRICTIVE FOR ALL TO SESSION_USER USING ((org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)) OR user_id = (SELECT NULLIF(current_setting('app.current_user_id', true), '')::uuid) OR id = (SELECT NULLIF(current_setting('app.current_org_assignment', true), '')::uuid) OR service_principal)) WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
