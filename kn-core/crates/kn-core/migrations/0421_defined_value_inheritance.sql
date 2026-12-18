-- R30: resolution reads published definitions at a record's ancestors inside the writer's
-- transaction. Keep the ordinary tables' node policies for setup CRUD.
CREATE FUNCTION kn_defined_value_candidates(p_tenant uuid, p_field uuid, p_hashes text[], p_node uuid)
RETURNS TABLE (id uuid, selector jsonb, effective_from text, effective_to text, version integer, depth smallint, root boolean)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, public
AS $$
    SELECT s.id, s.selector, s.effective_from::text, s.effective_to::text, s.version, c.depth,
           s.org_node_id = s.tenant_id
    FROM public.field_definition_set s
    JOIN public.org_node_closure c
        ON c.tenant_id = s.tenant_id AND c.ancestor_id = s.org_node_id
       AND c.descendant_id = COALESCE(p_node, p_tenant)
    WHERE s.tenant_id = p_tenant AND s.field_id = p_field AND s.status = 'published'
      AND s.selector_hash = ANY(p_hashes)
      AND p_tenant = COALESCE((SELECT public.kn_pinned_tenant()),
                             NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)
$$;

-- A stored pin can survive retirement or a record move. The writer has either resolved a
-- candidate or read the pin from the stored record before asking for its items.
CREATE FUNCTION kn_defined_value_pinned_items(p_tenant uuid, p_set uuid)
RETURNS SETOF jsonb
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, public
AS $$
    SELECT to_jsonb(d)
    FROM public.field_definition d
    JOIN public.field_definition_set s ON s.tenant_id = d.tenant_id AND s.id = d.set_id
    WHERE d.tenant_id = p_tenant AND d.set_id = p_set AND s.status <> 'draft'
      AND p_tenant = COALESCE((SELECT public.kn_pinned_tenant()),
                             NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)
    ORDER BY d.item_order NULLS LAST, d.key
$$;

-- R25: a definition's read gate also applies when the stored value uses an inherited or
-- retired set. Only the permission names and keys are needed for the field's read scope.
CREATE FUNCTION kn_defined_value_read_permissions(p_tenant uuid, p_field uuid)
RETURNS TABLE (key text, read_permission text)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, public
AS $$
    SELECT DISTINCT d.key, d.read_permission
    FROM public.field_definition d
    JOIN public.field_definition_set s ON s.tenant_id = d.tenant_id AND s.id = d.set_id
    WHERE d.tenant_id = p_tenant AND s.field_id = p_field AND d.read_permission IS NOT NULL
      AND p_tenant = COALESCE((SELECT public.kn_pinned_tenant()),
                             NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)
$$;

REVOKE ALL ON FUNCTION kn_defined_value_candidates(uuid, uuid, text[], uuid),
    kn_defined_value_pinned_items(uuid, uuid), kn_defined_value_read_permissions(uuid, uuid) FROM PUBLIC;
DO $$
BEGIN
    EXECUTE format('GRANT EXECUTE ON FUNCTION kn_defined_value_candidates(uuid, uuid, text[], uuid),
        kn_defined_value_pinned_items(uuid, uuid), kn_defined_value_read_permissions(uuid, uuid)
        TO %I, kn_org_root', session_user);
END
$$;
