-- The standard tree policies use a planner-visible stable node setting in their
-- own-subtree read and update probes. Keep the existing roles and write checks.
-- Special assignment policies have different admission rules and are untouched.
-- The tenant data-schema reconciler replaces user collection policies.
DO $reach$
DECLARE
    old_down constant text := $q$org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid))$q$;
    old_up constant text := $q$org_node_id IN (SELECT c.ancestor_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.descendant_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid))$q$;
    point_down constant text := $q$EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = NULLIF(current_setting('app.current_org_node', true), '')::uuid AND c.descendant_id = org_node_id)$q$;
    point_up constant text := $q$EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = org_node_id AND c.descendant_id = NULLIF(current_setting('app.current_org_node', true), '')::uuid)$q$;
    read_extras constant text := $q$org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c JOIN public.org_assignment_node x ON x.tenant_id = c.tenant_id AND x.node_id = c.ancestor_id WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND x.assignment_id = (SELECT NULLIF(current_setting('app.current_org_assignment', true), '')::uuid) AND (x.expires_at IS NULL OR x.expires_at > now()) AND NOT EXISTS (SELECT 1 FROM public.org_node_closure k JOIN public.org_node s ON s.tenant_id = k.tenant_id AND s.id = k.ancestor_id WHERE k.tenant_id = c.tenant_id AND k.descendant_id = x.node_id AND s.status = 'SUSPENDED'))$q$;
    write_extras constant text := $q$org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c JOIN public.org_assignment_node x ON x.tenant_id = c.tenant_id AND x.node_id = c.ancestor_id WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND x.assignment_id = (SELECT NULLIF(current_setting('app.current_org_assignment', true), '')::uuid) AND x.access = 'write' AND (x.expires_at IS NULL OR x.expires_at > now()) AND NOT EXISTS (SELECT 1 FROM public.org_node_closure k JOIN public.org_node s ON s.tenant_id = k.tenant_id AND s.id = k.ancestor_id WHERE k.tenant_id = c.tenant_id AND k.descendant_id = x.node_id AND s.status = 'SUSPENDED'))$q$;
    legacy_down text;
    legacy_up text;
    legacy_update text;
    target record;
    read_own text;
BEGIN
    -- Compare the legacy definitions as this server deparses them, just like
    -- kn-db's catalog check. Do not replace policies with a different shape.
    CREATE TEMP TABLE kn_legacy_tree_policy (org_node_id uuid) ON COMMIT DROP;
    EXECUTE format('CREATE POLICY legacy_down ON kn_legacy_tree_policy USING ((%s OR %s))', old_down, read_extras);
    EXECUTE format('CREATE POLICY legacy_up ON kn_legacy_tree_policy USING (((%s OR %s) OR %s))', old_down, old_up, read_extras);
    EXECUTE format('CREATE POLICY legacy_update ON kn_legacy_tree_policy USING ((%s OR %s))', old_down, write_extras);
    SELECT pg_get_expr(polqual, polrelid) INTO STRICT legacy_down FROM pg_policy
    WHERE polrelid = 'pg_temp.kn_legacy_tree_policy'::regclass AND polname = 'legacy_down';
    SELECT pg_get_expr(polqual, polrelid) INTO STRICT legacy_up FROM pg_policy
    WHERE polrelid = 'pg_temp.kn_legacy_tree_policy'::regclass AND polname = 'legacy_up';
    SELECT pg_get_expr(polqual, polrelid) INTO STRICT legacy_update FROM pg_policy
    WHERE polrelid = 'pg_temp.kn_legacy_tree_policy'::regclass AND polname = 'legacy_update';

    FOR target IN
        SELECT c.relname, pg_get_expr(r.polqual, r.polrelid) = legacy_up AS reads_up
        FROM pg_class c
        JOIN pg_namespace n ON n.oid = c.relnamespace
        JOIN pg_policy r ON r.polrelid = c.oid AND r.polname = 'org_node_reach'
        JOIN pg_policy u ON u.polrelid = c.oid AND u.polname = 'org_node_reach_update'
        WHERE n.nspname = 'public'
          AND r.polcmd = '*' AND NOT r.polpermissive AND r.polwithcheck IS NOT NULL
          AND u.polcmd = 'w' AND NOT u.polpermissive AND u.polwithcheck IS NULL
          AND pg_get_expr(r.polqual, r.polrelid) IN (legacy_down, legacy_up)
          AND pg_get_expr(u.polqual, u.polrelid) = legacy_update
        ORDER BY c.relname
    LOOP
        read_own := CASE WHEN target.reads_up
                         THEN format('(%s OR %s)', point_down, point_up)
                         ELSE point_down END;
        EXECUTE format('ALTER POLICY org_node_reach ON public.%I USING ((%s OR %s))',
                       target.relname, read_own, read_extras);
        EXECUTE format('ALTER POLICY org_node_reach_update ON public.%I USING ((%s OR %s))',
                       target.relname, point_down, write_extras);
    END LOOP;
END $reach$;
