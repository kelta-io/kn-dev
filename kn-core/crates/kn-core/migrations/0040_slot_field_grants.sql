-- Kelta Next core schema 0040 (spec p2/24): `ui-slot-assignments` joins the collections marked
-- `fieldGrants: false`, since the manifest reads it with no read scope. Like 0026, this step
-- refuses to run while such a grant exists, and names it, so no restriction silently turns VISIBLE.
DO $$
DECLARE
    found text;
BEGIN
    SELECT string_agg(g.id::text || ' (' || c.name || '.' || f.name || ')', ', ') INTO found
    FROM profile_field_permission g
    JOIN field f ON f.tenant_id = g.tenant_id AND f.id = g.field_id
    JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id
    WHERE c.name = 'ui-slot-assignments';
    IF found IS NOT NULL THEN
        RAISE EXCEPTION 'field grants on collections that take none: %', found;
    END IF;
END
$$;
