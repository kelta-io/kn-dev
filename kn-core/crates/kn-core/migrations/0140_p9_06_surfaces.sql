-- Kn-dev spec p9/06 R26, R30, R32, R33: approvals, bulk jobs, documents and operation plans carry
-- a node.
--
-- An approval request and its assignments sit at their record's node at submit (R26); a bulk job,
-- its parsed rows and its results at the creator's bound node, the job also with the assignment
-- it acts through and when that context was last seen alive (R30, R1's check); a generated
-- document at its source record's node (R32). Each is tree-scoped `node`/`down`. An operation plan
-- keeps the drafting request's assignment (R33) and stays a user-scoped table. Nothing is in
-- production, so existing rows move to the root (`bound_at` = their `created_at`), and a job's
-- rows and results follow their job.

-- R30: a bulk job is work (R1).
ALTER TABLE bulk_job
    ADD COLUMN org_node_id uuid,
    ADD COLUMN org_assignment_id uuid,
    ADD COLUMN bound_at timestamptz;
UPDATE bulk_job SET org_node_id = tenant_id, bound_at = created_at;
ALTER TABLE bulk_job
    ALTER COLUMN org_node_id SET NOT NULL,
    ALTER COLUMN bound_at SET NOT NULL,
    ADD CONSTRAINT bulk_job_context_check CHECK (org_assignment_id IS NOT NULL OR org_node_id = tenant_id);
-- R4: a batch whose context ended ends the job `ORG_CONTEXT_ENDED`.
ALTER TABLE bulk_job DROP CONSTRAINT bulk_job_error_code_check;
ALTER TABLE bulk_job ADD CONSTRAINT bulk_job_error_code_check
    CHECK (error_code IN ('ACTOR_UNAVAILABLE', 'CREDENTIAL_REVOKED', 'COLLECTION_GONE', 'TIMEOUT', 'EXHAUSTED',
                          'ABANDONED', 'ORG_CONTEXT_ENDED'));
CREATE INDEX no_bulk_job ON bulk_job (tenant_id, org_node_id, created_at, id);
CREATE POLICY org_node_reach ON public.bulk_job AS RESTRICTIVE FOR ALL TO SESSION_USER
    USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)))
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_insert ON public.bulk_job AS RESTRICTIVE FOR INSERT TO kn_org_root
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_update ON public.bulk_job AS RESTRICTIVE FOR UPDATE TO kn_org_root
    USING (true) WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));

ALTER TABLE bulk_job_row ADD COLUMN org_node_id uuid;
UPDATE bulk_job_row r SET org_node_id = j.org_node_id
    FROM bulk_job j WHERE j.tenant_id = r.tenant_id AND j.id = r.job_id;
ALTER TABLE bulk_job_row ALTER COLUMN org_node_id SET NOT NULL;
CREATE INDEX no_bulk_job_row ON bulk_job_row (tenant_id, org_node_id, created_at, id);
CREATE POLICY org_node_reach ON public.bulk_job_row AS RESTRICTIVE FOR ALL TO SESSION_USER
    USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)))
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_insert ON public.bulk_job_row AS RESTRICTIVE FOR INSERT TO kn_org_root
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_update ON public.bulk_job_row AS RESTRICTIVE FOR UPDATE TO kn_org_root
    USING (true) WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));

ALTER TABLE bulk_job_result ADD COLUMN org_node_id uuid;
UPDATE bulk_job_result r SET org_node_id = j.org_node_id
    FROM bulk_job j WHERE j.tenant_id = r.tenant_id AND j.id = r.job_id;
ALTER TABLE bulk_job_result ALTER COLUMN org_node_id SET NOT NULL;
CREATE INDEX no_bulk_job_result ON bulk_job_result (tenant_id, org_node_id, created_at, id);
CREATE POLICY org_node_reach ON public.bulk_job_result AS RESTRICTIVE FOR ALL TO SESSION_USER
    USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)))
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_insert ON public.bulk_job_result AS RESTRICTIVE FOR INSERT TO kn_org_root
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_update ON public.bulk_job_result AS RESTRICTIVE FOR UPDATE TO kn_org_root
    USING (true) WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));

-- R26: a request and its assignments sit at the record's node at submit. No key to `org_node`:
-- a decided request outlives its node (R63 blocks a delete only for unfinished work).
ALTER TABLE approval_request ADD COLUMN org_node_id uuid;
UPDATE approval_request SET org_node_id = tenant_id;
ALTER TABLE approval_request ALTER COLUMN org_node_id SET NOT NULL;
CREATE INDEX no_approval_request ON approval_request (tenant_id, org_node_id, created_at, id);
CREATE POLICY org_node_reach ON public.approval_request AS RESTRICTIVE FOR ALL TO SESSION_USER
    USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)))
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_insert ON public.approval_request AS RESTRICTIVE FOR INSERT TO kn_org_root
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_update ON public.approval_request AS RESTRICTIVE FOR UPDATE TO kn_org_root
    USING (true) WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));

ALTER TABLE approval_assignment ADD COLUMN org_node_id uuid;
UPDATE approval_assignment a SET org_node_id = r.org_node_id
    FROM approval_request r WHERE r.tenant_id = a.tenant_id AND r.id = a.request_id;
UPDATE approval_assignment SET org_node_id = tenant_id WHERE org_node_id IS NULL;
ALTER TABLE approval_assignment ALTER COLUMN org_node_id SET NOT NULL;
CREATE INDEX no_approval_assignment ON approval_assignment (tenant_id, org_node_id, created_at, id);
CREATE POLICY org_node_reach ON public.approval_assignment AS RESTRICTIVE FOR ALL TO SESSION_USER
    USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)))
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_insert ON public.approval_assignment AS RESTRICTIVE FOR INSERT TO kn_org_root
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_update ON public.approval_assignment AS RESTRICTIVE FOR UPDATE TO kn_org_root
    USING (true) WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));

-- R32: a document sits at its source record's node at generation. Its pages, content, fields,
-- records and views are reached only through it.
ALTER TABLE document ADD COLUMN org_node_id uuid;
UPDATE document SET org_node_id = tenant_id;
ALTER TABLE document ALTER COLUMN org_node_id SET NOT NULL;
CREATE INDEX no_document ON document (tenant_id, org_node_id, created_at, id);
CREATE POLICY org_node_reach ON public.document AS RESTRICTIVE FOR ALL TO SESSION_USER
    USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)))
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_insert ON public.document AS RESTRICTIVE FOR INSERT TO kn_org_root
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_update ON public.document AS RESTRICTIVE FOR UPDATE TO kn_org_root
    USING (true) WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));

-- R33: the assignment of the request that drafted the plan; consumed only at that binding.
ALTER TABLE operation_plan ADD COLUMN org_assignment_id uuid;

-- R26, R30: the four collections are node-scoped (their package definitions say so too).
UPDATE collection SET tree_scope = 'node', tree_reads = 'down'
    WHERE system_collection IS TRUE
      AND name IN ('approval-requests', 'approval-assignments', 'bulk-jobs', 'bulk-job-results');
