-- Kn-dev spec p9/12 R23–R28, R37, R57: the freeze of an offboarding's subtree, and the columns the
-- offboarding's start, export and purge keep on its row.
--
-- - `kn_org_node_frozen()` (R27): a `BEFORE INSERT OR UPDATE OR DELETE` row trigger on every table
--   that holds a node's data. It first probes `ix_org_node_offboarding` for the row's tenant and
--   stops there when no node of the tenant is frozen; otherwise it checks the row's old and new
--   node with one closure probe (a node is frozen when it or an ancestor has an `offboarding_id`)
--   and raises SQLSTATE `KN409` (kn-db: `409 ORG_NODE_OFFBOARDING`, `DETAIL` the offboarding's id),
--   unless the operation is a `DELETE` while that offboarding is `PURGING` (R43).
--   On `org_node` itself the row's node is the row (its old id, its new parent); a move also
--   checks every node of the moved subtree; an update that changes only `offboarding_id` (R23's
--   set, R28's clear) passes. `org_node_domain` takes it on `INSERT` only (R26: a domain may be
--   removed from a frozen node, R39 needs it), and so do slice 09's `org_node_email_domain`,
--   `oidc_provider` and `auth_method`. Every user collection's table gets it from
--   core-storage (`DdlOp::CreateFrozenTrigger`: a new table's plan and reconcile's diff).
-- - `org_node_offboarding.requested_assignment_id` (R23, R35: the requester's root assignment, the
--   export's reader and the only fetcher), `cursor` and `phase` (R30, R40: the export's page and the
--   purge's phase, committed on the row with each step).
-- - R37: `errorCode` `UNCONFIRMED` names a `CANCELLED` row whose export expired unconfirmed; a
--   cancelled `EXPORT_FAILED` row keeps its code.

CREATE FUNCTION kn_org_node_frozen() RETURNS trigger LANGUAGE plpgsql
    SET search_path = pg_catalog, public AS $$
DECLARE
    tenant uuid;
    nodes uuid[];
    found uuid;
    found_status text;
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
    SELECT o.id, o.status INTO found, found_status
      FROM public.org_node_closure c
      JOIN public.org_node a ON a.tenant_id = c.tenant_id AND a.id = c.ancestor_id
      JOIN public.org_node_offboarding o ON o.tenant_id = a.tenant_id AND o.id = a.offboarding_id
     WHERE c.tenant_id = tenant AND c.descendant_id = ANY (nodes) AND a.offboarding_id IS NOT NULL
     LIMIT 1;
    IF found IS NULL OR (TG_OP = 'DELETE' AND found_status = 'PURGING') THEN
        IF TG_OP = 'DELETE' THEN RETURN OLD; END IF;
        RETURN NEW;
    END IF;
    RAISE EXCEPTION 'the org node is frozen by an offboarding' USING ERRCODE = 'KN409', DETAIL = found::text;
END
$$;

CREATE TRIGGER kn_org_node_frozen BEFORE INSERT OR UPDATE OR DELETE ON org_node
    FOR EACH ROW EXECUTE FUNCTION kn_org_node_frozen();
CREATE TRIGGER kn_org_node_frozen BEFORE INSERT OR UPDATE OR DELETE ON org_assignment
    FOR EACH ROW EXECUTE FUNCTION kn_org_node_frozen();
CREATE TRIGGER kn_org_node_frozen BEFORE INSERT OR UPDATE OR DELETE ON setting_value
    FOR EACH ROW EXECUTE FUNCTION kn_org_node_frozen();
CREATE TRIGGER kn_org_node_frozen BEFORE INSERT OR UPDATE OR DELETE ON org_node_invitation
    FOR EACH ROW EXECUTE FUNCTION kn_org_node_frozen();
CREATE TRIGGER kn_org_node_frozen BEFORE INSERT OR UPDATE OR DELETE ON document
    FOR EACH ROW EXECUTE FUNCTION kn_org_node_frozen();
CREATE TRIGGER kn_org_node_frozen BEFORE INSERT ON org_node_domain
    FOR EACH ROW EXECUTE FUNCTION kn_org_node_frozen();
-- Slice 09's node-bound sign-in rows, as a domain: none is added at a frozen node, and each may be
-- removed (R39 needs it). A tenant-wide row (`org_node_id` null) is never frozen.
CREATE TRIGGER kn_org_node_frozen BEFORE INSERT ON org_node_email_domain
    FOR EACH ROW EXECUTE FUNCTION kn_org_node_frozen();
CREATE TRIGGER kn_org_node_frozen BEFORE INSERT ON oidc_provider
    FOR EACH ROW EXECUTE FUNCTION kn_org_node_frozen();
CREATE TRIGGER kn_org_node_frozen BEFORE INSERT ON auth_method
    FOR EACH ROW EXECUTE FUNCTION kn_org_node_frozen();

ALTER TABLE org_node_offboarding
    ADD COLUMN requested_assignment_id uuid NOT NULL,
    ADD COLUMN cursor jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(cursor) = 'object'),
    ADD COLUMN phase text CHECK (char_length(phase) BETWEEN 1 AND 63);

ALTER TABLE org_node_offboarding DROP CONSTRAINT org_node_offboarding_error_code_check;
ALTER TABLE org_node_offboarding DROP CONSTRAINT org_node_offboarding_check;
ALTER TABLE org_node_offboarding ADD CONSTRAINT org_node_offboarding_error_code_check
    CHECK (error_code IN ('EXPORT_BUSY', 'EXPORT_TOO_LARGE', 'ORG_CONTEXT_ENDED', 'EXPORT_ERROR', 'UNCONFIRMED'));
ALTER TABLE org_node_offboarding ADD CONSTRAINT org_node_offboarding_error_code_status_check
    CHECK (CASE status
        WHEN 'EXPORT_FAILED' THEN error_code IS NOT NULL AND error_code <> 'UNCONFIRMED'
        WHEN 'CANCELLED' THEN true
        ELSE error_code IS NULL END);
