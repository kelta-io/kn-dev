-- Kelta Next core schema 0302 (kn-dev spec p10/10, relationship-based reach): an assignment's
-- extra nodes, and the reach policies that read them.
--
-- `org_assignment_node` is the `org-assignment-nodes` data collection (R10): a live assignment
-- may also reach the subtree of each extra node it names, read-only or read-write, until the
-- row's `expires_at`. The row sits at its assignment's node (`org_node_id`), as the assignment
-- does. It is deleted with its assignment (R17); a node it names cannot be deleted.
--
-- Every `node` tree set (kn-db `policy::tree_policies`, R14) gains the extra branch: its
-- `org_node_reach` reads the bound assignment's extras (`app.current_org_assignment`, set by every
-- binding below the root), its check and the new `org_node_reach_update` and `org_node_reach_delete`
-- write only the `write` ones. This migration rewrites the sixteen packaged `node` tables to that
-- text; `schema::tests::org_assignment_policies_are_rendered` compares it with kn-db's, and tenant data
-- schemas' user tables are rewritten by the storage reconcile (`ReplaceTreePolicies`).

CREATE TABLE org_assignment_node (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    org_node_id uuid NOT NULL,
    assignment_id uuid NOT NULL,
    node_id uuid NOT NULL,
    access text NOT NULL DEFAULT 'read' CHECK (access IN ('read', 'write')),
    source text CHECK (source IS NULL OR char_length(source) <= 100),
    expires_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    CONSTRAINT org_assignment_node_unique UNIQUE (tenant_id, assignment_id, node_id),
    FOREIGN KEY (tenant_id, assignment_id) REFERENCES org_assignment (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, node_id) REFERENCES org_node (tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, org_node_id) REFERENCES org_node (tenant_id, id)
);
CREATE INDEX org_assignment_node_created ON org_assignment_node (tenant_id, created_at DESC, id DESC);
CREATE INDEX ix_org_assignment_node_node ON org_assignment_node (tenant_id, node_id);
CREATE INDEX ix_org_assignment_node_assignment ON org_assignment_node (tenant_id, assignment_id, access);
CREATE INDEX no_org_assignment_node ON org_assignment_node (tenant_id, org_node_id, created_at, id);

-- R10: a row sits at its assignment's node, never elsewhere; the assignment and the node never change.
CREATE FUNCTION kn_org_assignment_node_before() RETURNS trigger LANGUAGE plpgsql
    SET search_path = pg_catalog, public AS $$
BEGIN
 IF TG_OP = 'UPDATE' AND (NEW.assignment_id IS DISTINCT FROM OLD.assignment_id OR NEW.node_id IS DISTINCT FROM OLD.node_id) THEN
  RAISE EXCEPTION 'an assignment node row''s assignment and node never change' USING ERRCODE = 'check_violation';
 END IF;
 IF NOT EXISTS (SELECT 1 FROM org_assignment a WHERE a.tenant_id = NEW.tenant_id AND a.id = NEW.assignment_id
                AND a.org_node_id = NEW.org_node_id) THEN
  RAISE EXCEPTION 'an assignment node row sits at its assignment''s node' USING ERRCODE = 'check_violation';
 END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER org_assignment_node_before BEFORE INSERT OR UPDATE ON org_assignment_node
    FOR EACH ROW EXECUTE FUNCTION kn_org_assignment_node_before();

ALTER TABLE org_assignment_node ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY org_assignment_node FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON org_assignment_node FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
CREATE POLICY org_node_reach ON public.org_assignment_node AS RESTRICTIVE FOR ALL TO SESSION_USER USING ((org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)) OR assignment_id = (SELECT NULLIF(current_setting('app.current_org_assignment', true), '')::uuid))) WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_reach_update ON public.org_assignment_node AS RESTRICTIVE FOR UPDATE TO SESSION_USER USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)));
CREATE POLICY org_node_reach_delete ON public.org_assignment_node AS RESTRICTIVE FOR DELETE TO SESSION_USER USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)));
CREATE POLICY org_node_root_insert ON public.org_assignment_node AS RESTRICTIVE FOR INSERT TO kn_org_root WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_update ON public.org_assignment_node AS RESTRICTIVE FOR UPDATE TO kn_org_root USING (true) WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));

-- R14: the packaged `node` tables' reach policies, rewritten to kn-db's text. The three texts are
-- the ones `policy::tree_policies(Node { up: false })` renders for `org_node_reach`'s `USING` and
-- `WITH CHECK` and for the update and delete policies' `USING`.
DO $reach$
DECLARE
 t text;
 reach_using constant text := $q$(org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)) OR org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c JOIN public.org_assignment_node x ON x.tenant_id = c.tenant_id AND x.node_id = c.ancestor_id WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND x.assignment_id = (SELECT NULLIF(current_setting('app.current_org_assignment', true), '')::uuid) AND (x.expires_at IS NULL OR x.expires_at > now()) AND NOT EXISTS (SELECT 1 FROM public.org_node_closure k JOIN public.org_node s ON s.tenant_id = k.tenant_id AND s.id = k.ancestor_id WHERE k.tenant_id = c.tenant_id AND k.descendant_id = x.node_id AND s.status = 'SUSPENDED')))$q$;
 reach_check constant text := $q$(EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id) OR org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c JOIN public.org_assignment_node x ON x.tenant_id = c.tenant_id AND x.node_id = c.ancestor_id WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND x.assignment_id = (SELECT NULLIF(current_setting('app.current_org_assignment', true), '')::uuid) AND x.access = 'write' AND (x.expires_at IS NULL OR x.expires_at > now()) AND NOT EXISTS (SELECT 1 FROM public.org_node_closure k JOIN public.org_node s ON s.tenant_id = k.tenant_id AND s.id = k.ancestor_id WHERE k.tenant_id = c.tenant_id AND k.descendant_id = x.node_id AND s.status = 'SUSPENDED')))$q$;
 write_using constant text := $q$(org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)) OR org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c JOIN public.org_assignment_node x ON x.tenant_id = c.tenant_id AND x.node_id = c.ancestor_id WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND x.assignment_id = (SELECT NULLIF(current_setting('app.current_org_assignment', true), '')::uuid) AND x.access = 'write' AND (x.expires_at IS NULL OR x.expires_at > now()) AND NOT EXISTS (SELECT 1 FROM public.org_node_closure k JOIN public.org_node s ON s.tenant_id = k.tenant_id AND s.id = k.ancestor_id WHERE k.tenant_id = c.tenant_id AND k.descendant_id = x.node_id AND s.status = 'SUSPENDED')))$q$;
BEGIN
 FOREACH t IN ARRAY ARRAY['approval_assignment', 'approval_request', 'bulk_job', 'bulk_job_result', 'bulk_job_row', 'calculation_run', 'calculation_subject', 'calculation_subject_input', 'data_snapshot', 'data_snapshot_item', 'document', 'flow_run', 'flow_run_step', 'flow_signal', 'record_transition', 'org_node_invitation'] LOOP
  EXECUTE format('ALTER POLICY org_node_reach ON public.%I USING (%s) WITH CHECK (%s)', t, reach_using, reach_check);
  EXECUTE format('CREATE POLICY org_node_reach_update ON public.%I AS RESTRICTIVE FOR UPDATE TO SESSION_USER USING (%s)', t, write_using);
  EXECUTE format('CREATE POLICY org_node_reach_delete ON public.%I AS RESTRICTIVE FOR DELETE TO SESSION_USER USING (%s)', t, write_using);
 END LOOP;
END $reach$;

-- R1: `reach_relation` is the `reach-relations` config type: a relation collection, the fields
-- that name the user and the subject, and an optional active condition. Config is tenant-wide, so
-- the table has no node.
CREATE TABLE reach_relation (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100),
    description text,
    active boolean NOT NULL DEFAULT true,
    collection_name text NOT NULL,
    user_field text NOT NULL,
    subject_field text NOT NULL,
    active_when text,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);
CREATE INDEX reach_relation_collection ON reach_relation (tenant_id, collection_name);
ALTER TABLE reach_relation ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY reach_relation FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON reach_relation FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
