-- Kn-dev spec p9/12 R43: the purge's own deletes inside a frozen subtree.
--
-- A purge deletes a page of records; a reference to them from another record of the subtree is
-- `ON DELETE SET NULL`, an UPDATE of a frozen row, which 0161's trigger refused, so the purge
-- could not delete a record another record of S names (a lookup or a tree's parent). The trigger
-- now also lets an UPDATE pass while the offboarding that freezes the row is `PURGING` and the
-- transaction is the purge's own: kn-core's purge step stamps the locked offboarding row's
-- `purge_xid` with its own transaction id before it deletes a page, and only that transaction
-- matches. Every other writer's UPDATE is refused as before, PURGING or not; only kn-core's
-- offboarding code writes `org_node_offboarding`.

ALTER TABLE org_node_offboarding ADD COLUMN purge_xid xid8;

CREATE OR REPLACE FUNCTION kn_org_node_frozen() RETURNS trigger LANGUAGE plpgsql
    SET search_path = pg_catalog, public AS $$
DECLARE
    tenant uuid;
    nodes uuid[];
    found uuid;
    found_status text;
    found_xid xid8;
BEGIN
    IF TG_OP = 'DELETE' THEN
        tenant := OLD.tenant_id;
    ELSE
        tenant := NEW.tenant_id;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM public.org_node f WHERE f.tenant_id = tenant AND f.offboarding_id IS NOT NULL) THEN
        IF TG_OP = 'DELETE' THEN RETURN OLD; END IF;
        RETURN NEW;
    END IF;
    IF TG_TABLE_SCHEMA = 'public' AND TG_TABLE_NAME = 'org_node' THEN
        IF TG_OP = 'UPDATE'
           AND (to_jsonb(NEW) - 'offboarding_id' - 'updated_at' - 'updated_by')
             = (to_jsonb(OLD) - 'offboarding_id' - 'updated_at' - 'updated_by') THEN
            RETURN NEW;
        END IF;
        IF TG_OP = 'INSERT' THEN
            nodes := ARRAY[NEW.parent_id];
        ELSIF TG_OP = 'UPDATE' THEN
            nodes := ARRAY[OLD.id, NEW.parent_id];
            IF NEW.parent_id IS DISTINCT FROM OLD.parent_id THEN
                -- A move takes its subtree along: a frozen node below the moved one is moved too.
                SELECT o.id, o.status INTO found, found_status
                  FROM public.org_node_closure c
                  JOIN public.org_node d ON d.tenant_id = c.tenant_id AND d.id = c.descendant_id
                  JOIN public.org_node_offboarding o ON o.tenant_id = d.tenant_id AND o.id = d.offboarding_id
                 WHERE c.tenant_id = tenant AND c.ancestor_id = OLD.id AND d.offboarding_id IS NOT NULL
                 LIMIT 1;
                IF found IS NOT NULL THEN
                    RAISE EXCEPTION 'the org node subtree is frozen by an offboarding'
                        USING ERRCODE = 'KN409', DETAIL = found::text;
                END IF;
            END IF;
        ELSE
            -- A node's delete removes its closure rows first (01 R10), so the probe starts at its
            -- parent, and its own column is read directly.
            IF OLD.offboarding_id IS NOT NULL THEN
                SELECT o.id, o.status INTO found, found_status
                  FROM public.org_node_offboarding o
                 WHERE o.tenant_id = tenant AND o.id = OLD.offboarding_id;
                IF found IS NOT NULL AND found_status <> 'PURGING' THEN
                    RAISE EXCEPTION 'the org node is frozen by an offboarding'
                        USING ERRCODE = 'KN409', DETAIL = found::text;
                END IF;
            END IF;
            nodes := ARRAY[OLD.parent_id];
        END IF;
    ELSIF TG_OP = 'INSERT' THEN
        nodes := ARRAY[NEW.org_node_id];
    ELSIF TG_OP = 'UPDATE' THEN
        nodes := ARRAY[OLD.org_node_id, NEW.org_node_id];
    ELSE
        nodes := ARRAY[OLD.org_node_id];
    END IF;
    SELECT o.id, o.status, o.purge_xid INTO found, found_status, found_xid
      FROM public.org_node_closure c
      JOIN public.org_node a ON a.tenant_id = c.tenant_id AND a.id = c.ancestor_id
      JOIN public.org_node_offboarding o ON o.tenant_id = a.tenant_id AND o.id = a.offboarding_id
     WHERE c.tenant_id = tenant AND c.descendant_id = ANY (nodes) AND a.offboarding_id IS NOT NULL
     LIMIT 1;
    IF found IS NULL OR (TG_OP = 'DELETE' AND found_status = 'PURGING')
       OR (TG_OP = 'UPDATE' AND found_status = 'PURGING'
           AND found_xid = pg_current_xact_id()) THEN
        IF TG_OP = 'DELETE' THEN RETURN OLD; END IF;
        RETURN NEW;
    END IF;
    RAISE EXCEPTION 'the org node is frozen by an offboarding' USING ERRCODE = 'KN409', DETAIL = found::text;
END
$$;
