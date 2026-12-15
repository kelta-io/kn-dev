-- Kelta Next core schema 0210 (spec p1/02 Q10, C7): a tenant's data schema is named for its slug,
-- `t_<slug>` with hyphens as underscores, not for its id (`t_<32 hex digits>`), so an operator
-- reading the database finds a tenant's tables by the name they know. A slug never changes
-- (spec p1/06 C5), so the name never goes stale. A slug has no underscore, so two slugs never
-- map to one name. A name over Postgres' 63 characters keeps 54 and ends `_<first 8 digits of the
-- slug's md5>`. A `data_schema` written explicitly is still kept (fixtures, the Phase 7 converter).

CREATE FUNCTION kn_tenant_schema_name(slug text) RETURNS text
    LANGUAGE sql
    IMMUTABLE
    SET search_path = pg_catalog, public
AS $$
    SELECT CASE
        WHEN char_length('t_' || replace(slug, '-', '_')) <= 63 THEN 't_' || replace(slug, '-', '_')
        ELSE left('t_' || replace(slug, '-', '_'), 54) || '_' || left(md5(slug), 8)
    END
$$;

CREATE OR REPLACE FUNCTION kn_tenant_data_schema() RETURNS trigger
    LANGUAGE plpgsql
    SET search_path = pg_catalog, public
AS $$
BEGIN
    IF NEW.data_schema IS NULL THEN
        NEW.data_schema := kn_tenant_schema_name(NEW.slug);
    END IF;
    RETURN NEW;
END
$$;

-- Existing tenants: rename a schema that still has the id-derived name. A schema never created
-- (a tenant with no table yet) only has its row changed; a name already taken stops the migration.
DO $$
DECLARE
    t record;
    new_name text;
BEGIN
    FOR t IN SELECT id, slug, data_schema FROM tenant
             WHERE data_schema ~ '^t_[0-9a-f]{32}$' ORDER BY id LOOP
        new_name := kn_tenant_schema_name(t.slug);
        IF new_name = t.data_schema THEN
            CONTINUE;
        END IF;
        IF EXISTS (SELECT 1 FROM pg_namespace WHERE nspname = new_name)
           OR EXISTS (SELECT 1 FROM tenant WHERE data_schema = new_name) THEN
            RAISE EXCEPTION 'cannot rename schema % of tenant %: % is taken', t.data_schema, t.slug, new_name;
        END IF;
        IF EXISTS (SELECT 1 FROM pg_namespace WHERE nspname = t.data_schema) THEN
            EXECUTE format('ALTER SCHEMA %I RENAME TO %I', t.data_schema, new_name);
        END IF;
        UPDATE tenant SET data_schema = new_name WHERE id = t.id;
    END LOOP;
END;
$$;
