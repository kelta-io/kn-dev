-- Kn-dev spec p8/25 R1, R2: notes and tasks on a record. An entry sits at its parent's org node
-- (R5): the reach policies are kn-db's `policy::tree_policies(Node { up: true })` text, so where
-- the parent's tree reads are wider the entry reads with it.
CREATE TABLE record_entry (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    org_node_id uuid NOT NULL,
    entry_type text NOT NULL CHECK (entry_type IN ('note', 'task')),
    record_collection text NOT NULL CHECK (char_length(record_collection) BETWEEN 1 AND 63),
    record_id uuid NOT NULL,
    title text CHECK (char_length(title) <= 200),
    body jsonb,
    assignee_id uuid,
    due_date date,
    status text CHECK (status IN ('open', 'done')),
    completed_at timestamptz,
    completed_by uuid,
    edited_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, assignee_id) REFERENCES platform_user (tenant_id, id) ON DELETE SET NULL (assignee_id)
);
-- A record's entries, newest first (R8), the caller's tasks (R17) and the tree's reads.
CREATE INDEX record_entry_record ON record_entry (tenant_id, record_collection, record_id, created_at DESC, id);
CREATE INDEX record_entry_assignee ON record_entry (tenant_id, assignee_id, status, due_date, id);
CREATE INDEX no_record_entry ON record_entry (tenant_id, org_node_id, created_at, id);
ALTER TABLE record_entry ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY record_entry FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON record_entry FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
CREATE POLICY org_node_reach ON public.record_entry AS RESTRICTIVE FOR ALL TO SESSION_USER
    USING ((org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)) OR org_node_id IN (SELECT c.ancestor_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.descendant_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid))) OR org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c JOIN public.org_assignment_node x ON x.tenant_id = c.tenant_id AND x.node_id = c.ancestor_id WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND x.assignment_id = (SELECT NULLIF(current_setting('app.current_org_assignment', true), '')::uuid) AND (x.expires_at IS NULL OR x.expires_at > now()) AND NOT EXISTS (SELECT 1 FROM public.org_node_closure k JOIN public.org_node s ON s.tenant_id = k.tenant_id AND s.id = k.ancestor_id WHERE k.tenant_id = c.tenant_id AND k.descendant_id = x.node_id AND s.status = 'SUSPENDED')))
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id) OR org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c JOIN public.org_assignment_node x ON x.tenant_id = c.tenant_id AND x.node_id = c.ancestor_id WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND x.assignment_id = (SELECT NULLIF(current_setting('app.current_org_assignment', true), '')::uuid) AND x.access = 'write' AND (x.expires_at IS NULL OR x.expires_at > now()) AND NOT EXISTS (SELECT 1 FROM public.org_node_closure k JOIN public.org_node s ON s.tenant_id = k.tenant_id AND s.id = k.ancestor_id WHERE k.tenant_id = c.tenant_id AND k.descendant_id = x.node_id AND s.status = 'SUSPENDED')));
CREATE POLICY org_node_reach_update ON public.record_entry AS RESTRICTIVE FOR UPDATE TO SESSION_USER
    USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)) OR org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c JOIN public.org_assignment_node x ON x.tenant_id = c.tenant_id AND x.node_id = c.ancestor_id WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND x.assignment_id = (SELECT NULLIF(current_setting('app.current_org_assignment', true), '')::uuid) AND x.access = 'write' AND (x.expires_at IS NULL OR x.expires_at > now()) AND NOT EXISTS (SELECT 1 FROM public.org_node_closure k JOIN public.org_node s ON s.tenant_id = k.tenant_id AND s.id = k.ancestor_id WHERE k.tenant_id = c.tenant_id AND k.descendant_id = x.node_id AND s.status = 'SUSPENDED')));
CREATE POLICY org_node_reach_delete ON public.record_entry AS RESTRICTIVE FOR DELETE TO SESSION_USER
    USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)) OR org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c JOIN public.org_assignment_node x ON x.tenant_id = c.tenant_id AND x.node_id = c.ancestor_id WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND x.assignment_id = (SELECT NULLIF(current_setting('app.current_org_assignment', true), '')::uuid) AND x.access = 'write' AND (x.expires_at IS NULL OR x.expires_at > now()) AND NOT EXISTS (SELECT 1 FROM public.org_node_closure k JOIN public.org_node s ON s.tenant_id = k.tenant_id AND s.id = k.ancestor_id WHERE k.tenant_id = c.tenant_id AND k.descendant_id = x.node_id AND s.status = 'SUSPENDED')));
CREATE POLICY org_node_root_insert ON public.record_entry AS RESTRICTIVE FOR INSERT TO kn_org_root
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_update ON public.record_entry AS RESTRICTIVE FOR UPDATE TO kn_org_root
    USING (true) WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE TRIGGER kn_org_node_frozen BEFORE INSERT OR UPDATE OR DELETE ON record_entry
    FOR EACH ROW EXECUTE FUNCTION kn_org_node_frozen();

-- R9: the composer a collection offers; empty offers none.
ALTER TABLE collection ADD COLUMN composer jsonb NOT NULL DEFAULT '[]'::jsonb;

-- R21, R22: the `notes` source kind and the content link of a source.
ALTER TABLE activity_source DROP CONSTRAINT activity_source_kind_check;
ALTER TABLE activity_source ADD CONSTRAINT activity_source_kind_check CHECK (kind IN ('versions', 'entries', 'notes'));
ALTER TABLE activity_source ADD COLUMN link text;
