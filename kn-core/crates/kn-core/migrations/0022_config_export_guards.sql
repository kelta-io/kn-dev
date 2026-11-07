-- Kelta Next core schema 0022 (spec p2/20 annex → Universal writer footprint): the export fence
-- relations. A configuration export locks `public.kn_export_catalog_guard` and its target's
-- `<data_schema>._kn_export_snapshot_guard` in SHARE mode before its first snapshot query; a
-- protected writer locks the same relations in ROW EXCLUSIVE mode before any other lock. They
-- hold no row, so they have no id, no tenant_id and no policy: only their lock matters.

CREATE TABLE public.kn_export_catalog_guard ();
ALTER TABLE public.kn_export_catalog_guard ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.kn_export_catalog_guard FORCE ROW LEVEL SECURITY;

-- Every tenant gets its guard with its row, in the same transaction: a schema that is not there
-- is created with it, and slice p1/07's later `CREATE SCHEMA IF NOT EXISTS` keeps it. The guard
-- is a plain CREATE: a relation someone else made under that name is refused, never adopted.
CREATE FUNCTION kn_tenant_export_guard() RETURNS trigger
    LANGUAGE plpgsql
    SECURITY DEFINER
    SET search_path = pg_catalog, public
AS $$
BEGIN
    EXECUTE format('CREATE SCHEMA IF NOT EXISTS %I AUTHORIZATION kn_platform', NEW.data_schema);
    EXECUTE format('CREATE TABLE %I._kn_export_snapshot_guard ()', NEW.data_schema);
    EXECUTE format('ALTER TABLE %I._kn_export_snapshot_guard ENABLE ROW LEVEL SECURITY', NEW.data_schema);
    EXECUTE format('ALTER TABLE %I._kn_export_snapshot_guard FORCE ROW LEVEL SECURITY', NEW.data_schema);
    RETURN NEW;
END;
$$;

CREATE TRIGGER kn_tenant_export_guard
    AFTER INSERT ON tenant
    FOR EACH ROW EXECUTE FUNCTION kn_tenant_export_guard();

DO $$
DECLARE
    schema_name text;
BEGIN
    FOR schema_name IN SELECT data_schema FROM tenant ORDER BY id LOOP
        EXECUTE format('CREATE SCHEMA IF NOT EXISTS %I AUTHORIZATION kn_platform', schema_name);
        EXECUTE format('CREATE TABLE %I._kn_export_snapshot_guard ()', schema_name);
        EXECUTE format('ALTER TABLE %I._kn_export_snapshot_guard ENABLE ROW LEVEL SECURITY', schema_name);
        EXECUTE format('ALTER TABLE %I._kn_export_snapshot_guard FORCE ROW LEVEL SECURITY', schema_name);
    END LOOP;
END;
$$;
