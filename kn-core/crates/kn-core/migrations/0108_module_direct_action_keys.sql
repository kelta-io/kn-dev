-- Kn-dev spec p6/06 C15: the view checker admits a `module` invoke whose operation is a direct
-- action of an install.
--
-- `tenant_module.direct_actions` is the installed version's direct actions as tool keys
-- (`<moduleId>.<key>`): each manifest action with `direct: true`, a `permission` and no
-- `async.maxDurationSeconds` (spec p5/16 C1, `core_modules::direct::tool_keys`). The module apply
-- writes it with the version, in the same transaction. A registered version's manifest is a
-- platform row a tenant transaction cannot read, so the view checker reads this column instead.
--
-- Existing installs take it from the version they run, whichever store holds it.
ALTER TABLE tenant_module ADD COLUMN direct_actions text[] NOT NULL DEFAULT '{}';

UPDATE tenant_module m SET direct_actions = COALESCE((
    SELECT array_agg(DISTINCT m.module_id || '.' || (a->>'key') ORDER BY m.module_id || '.' || (a->>'key'))
      FROM jsonb_array_elements(
          CASE WHEN jsonb_typeof(v.manifest->'actions') = 'array' THEN v.manifest->'actions' ELSE '[]'::jsonb END
      ) a
     WHERE jsonb_typeof(a->'key') = 'string'
       AND a->'direct' = 'true'::jsonb
       AND jsonb_typeof(a->'permission') = 'string'
       AND jsonb_typeof(a #> '{async,maxDurationSeconds}') IS DISTINCT FROM 'number'
), '{}')
FROM (
    SELECT t.tenant_id, t.id, COALESCE(tv.manifest, rv.manifest) AS manifest
      FROM tenant_module t
      LEFT JOIN tenant_module_version tv ON tv.tenant_id = t.tenant_id AND tv.id = t.tenant_module_version_id
      LEFT JOIN module_version rv ON rv.id = t.module_version_id
) v
WHERE v.tenant_id = m.tenant_id AND v.id = m.id AND v.manifest IS NOT NULL;
