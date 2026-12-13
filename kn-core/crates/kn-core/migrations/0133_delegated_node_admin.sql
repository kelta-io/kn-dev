-- Kelta Next core schema 0133 (kn-dev spec p9/07, delegated node administration, §7).
--
-- R14: `org_assignment` is tree-scoped (`org-assignments` `treeScope: node`, `treeReads: down`).
-- It is one `public` table, so its policies are rendered here, not by `ReplaceTreePolicies`: the
-- bound-user set of kn-db's `policy::bound_user_tree_policies` (03's `org_node_reach` with one
-- more read branch, the binding's own user's rows, which `NodeBinding::node_of_user` sets in
-- `app.current_user_id`; every write keeps the reach), 03 R8's root write checks, and the
-- node-order index `no_org_assignment` (03 R12). kn-core's
-- `schema::tests::org_assignment_policies_are_rendered` compares this text with kn-db's.
-- The read branch also takes a service principal's root assignment (`service_principal`, kept
-- from the profile by a trigger): a module's or connected app's principal runs in the write's own
-- transaction at the caller's binding (03 R33), so it is read at every node, never written there.
--
-- R18: `platform_user.assignment_count`, kept by a trigger on every assignment insert and delete
-- (so every writer, `write_root` included, keeps it). A node admin owns a user when the count
-- equals the user's assignments below its node, read after it locks the user's row; the trigger
-- updates that row, so an assignment created anywhere at the same time waits for the lock.
--
-- R11, R15, R19: who suspended a node or an assignment, or deactivated a user: the binding node
-- of the node admin that did (null for a root binding or any other writer). A node admin undoes
-- only a stamp at or below its own node.
--
-- R20, R22, R23: `org_node_invitation`, one row per invitation to a node: its id, kn-identity's
-- delivery receipt (read by `GET /internal/tenants/{tenantId}/org-node-invitations/{id}`) and
-- the inviter's rate count. Tree-scoped at the invited node (convention 8); kept 30 days.
--
-- R5: `profile.assignable_profiles`, the ceiling's list (names, sorted, `x-kn-ref` by key).
-- R35: `ui_route.node_admin`, the setup routes a binding below the root sees.

CREATE INDEX no_org_assignment ON org_assignment (tenant_id, org_node_id, created_at, id);

ALTER TABLE org_assignment ADD COLUMN service_principal boolean NOT NULL DEFAULT false;
UPDATE org_assignment a SET service_principal = true
  FROM profile p WHERE p.tenant_id = a.tenant_id AND p.id = a.profile_id AND p.service_principal;
-- Every insert and update takes the flag from the row's profile: no writer sets it.
CREATE FUNCTION kn_org_assignment_service_flag() RETURNS trigger LANGUAGE plpgsql
    SET search_path = pg_catalog, public AS $$
BEGIN
 NEW.service_principal := coalesce((SELECT p.service_principal FROM profile p
   WHERE p.tenant_id = NEW.tenant_id AND p.id = NEW.profile_id), false);
 RETURN NEW;
END $$;
CREATE TRIGGER org_assignment_service_flag BEFORE INSERT OR UPDATE ON org_assignment
    FOR EACH ROW EXECUTE FUNCTION kn_org_assignment_service_flag();
CREATE POLICY org_node_reach ON public.org_assignment AS RESTRICTIVE FOR ALL TO SESSION_USER USING ((org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)) OR user_id = (SELECT NULLIF(current_setting('app.current_user_id', true), '')::uuid) OR service_principal)) WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_reach_update ON public.org_assignment AS RESTRICTIVE FOR UPDATE TO SESSION_USER USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)));
CREATE POLICY org_node_reach_delete ON public.org_assignment AS RESTRICTIVE FOR DELETE TO SESSION_USER USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)));
CREATE POLICY org_node_root_insert ON public.org_assignment AS RESTRICTIVE FOR INSERT TO kn_org_root WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_update ON public.org_assignment AS RESTRICTIVE FOR UPDATE TO kn_org_root USING (true) WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));

ALTER TABLE platform_user
    ADD COLUMN assignment_count integer NOT NULL DEFAULT 0 CHECK (assignment_count >= 0),
    ADD COLUMN deactivated_by_node uuid;
UPDATE platform_user u SET assignment_count = (
    SELECT count(*) FROM org_assignment a WHERE a.tenant_id = u.tenant_id AND a.user_id = u.id)
 WHERE EXISTS (SELECT 1 FROM org_assignment a WHERE a.tenant_id = u.tenant_id AND a.user_id = u.id);

CREATE FUNCTION kn_org_assignment_count() RETURNS trigger LANGUAGE plpgsql
    SET search_path = pg_catalog, public AS $$
BEGIN
 IF TG_OP = 'INSERT' THEN
  UPDATE platform_user SET assignment_count = assignment_count + 1
   WHERE tenant_id = NEW.tenant_id AND id = NEW.user_id;
 ELSE
  UPDATE platform_user SET assignment_count = assignment_count - 1
   WHERE tenant_id = OLD.tenant_id AND id = OLD.user_id;
 END IF;
 RETURN NULL;
END $$;
CREATE TRIGGER org_assignment_count AFTER INSERT OR DELETE ON org_assignment
    FOR EACH ROW EXECUTE FUNCTION kn_org_assignment_count();

ALTER TABLE org_node ADD COLUMN suspended_by_node uuid;
ALTER TABLE org_assignment ADD COLUMN suspended_by_node uuid;

CREATE TABLE org_node_invitation (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    org_node_id uuid NOT NULL,
    inviter_id uuid NOT NULL,
    binding_node_id uuid NOT NULL,
    profile_id uuid NOT NULL,
    org_assignment_id uuid NOT NULL,
    user_id uuid NOT NULL,
    existing_user boolean NOT NULL,
    user_type text NOT NULL CHECK (user_type IN ('INTERNAL', 'PORTAL')),
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id)
);
CREATE INDEX no_org_node_invitation ON org_node_invitation (tenant_id, org_node_id, created_at, id);
CREATE INDEX ix_org_node_invitation_inviter ON org_node_invitation (tenant_id, inviter_id, created_at);
CREATE INDEX ix_org_node_invitation_created ON org_node_invitation (created_at);
ALTER TABLE org_node_invitation ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY org_node_invitation FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON org_node_invitation FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
CREATE POLICY org_node_reach ON public.org_node_invitation AS RESTRICTIVE FOR ALL TO SESSION_USER USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid))) WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_insert ON public.org_node_invitation AS RESTRICTIVE FOR INSERT TO kn_org_root WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_update ON public.org_node_invitation AS RESTRICTIVE FOR UPDATE TO kn_org_root USING (true) WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));

ALTER TABLE profile ADD COLUMN assignable_profiles jsonb DEFAULT '[]'::jsonb;

ALTER TABLE ui_route ADD COLUMN node_admin boolean NOT NULL DEFAULT false;
