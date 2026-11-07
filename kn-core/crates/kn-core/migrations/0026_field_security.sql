-- Kelta Next core schema 0025 (spec p2/24): field-level security. A field grant has an evaluator
-- only where a collection is read through a read scope, so the collections marked
-- `fieldGrants: false` take none. This step refuses to run while such a grant exists, and names
-- it, so no restriction silently turns VISIBLE.
DO $$
DECLARE
    found text;
BEGIN
    SELECT string_agg(g.id::text || ' (' || c.name || '.' || f.name || ')', ', ') INTO found
    FROM profile_field_permission g
    JOIN field f ON f.tenant_id = g.tenant_id AND f.id = g.field_id
    JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id
    WHERE c.name IN (
        'profiles', 'profile-system-permissions', 'profile-object-permissions',
        'profile-field-permissions', 'tenants', 'setting-values', 'ui-routes',
        'ui-setup-categories', 'global-picklists', 'field-types', 'permissions', 'components',
        'message-templates', 'ui-views', 'ui-menus'
    );
    IF found IS NOT NULL THEN
        RAISE EXCEPTION 'field grants on collections that take none: %', found;
    END IF;
END
$$;

-- Qualified fields a permission's route serves as stored copies (spec p2/24 → Copies).
ALTER TABLE permission ADD COLUMN copies jsonb NOT NULL DEFAULT '[]'::jsonb;

-- Name to field identity at write time (spec p2/24 §5.4). Old rows stay NULL: their keys are
-- omitted for everyone, because guessing a mapping is the default-VISIBLE this slice refuses.
ALTER TABLE record_version ADD COLUMN field_ids jsonb;
