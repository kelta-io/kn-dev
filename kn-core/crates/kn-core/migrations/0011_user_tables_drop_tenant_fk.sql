-- User tables without the tenant foreign key (spec p2/12, D3): drops, in every tenant's data
-- schema, each foreign key whose one column is tenant_id and whose referenced table is
-- public.tenant. Earlier releases created it as fk_<t>_tenant; it made every DROP of a user
-- table wait for every tenant's open writes (each write holds ROW SHARE on public.tenant).
-- `migrate`'s reconcile-collection-tables step then adds ck_<t>_tenant, the constant CHECK that
-- replaces it, to every table, one tenant per DDL session.
--
-- The keys are found by definition (pg_constraint), never by name, so a bounded (hashed) name
-- is found too. Platform infrastructure, in migrate's one PlatformTx (agent guide rule 4).
-- Idempotent: a second run finds nothing. Takes ACCESS EXCLUSIVE on public.tenant once, at
-- deploy time.

DO $$
DECLARE
    statements text[];
    statement text;
BEGIN
    -- Collected first: dropping a key alters public.tenant (its referential triggers), which
    -- PostgreSQL refuses while a loop's open cursor still reads it.
    SELECT coalesce(array_agg(format('ALTER TABLE %I.%I DROP CONSTRAINT %I',
                                     n.nspname, c.relname, con.conname)
                              ORDER BY n.nspname, c.relname, con.conname), '{}')
    INTO statements
    FROM pg_constraint con
    JOIN pg_class c ON c.oid = con.conrelid
    JOIN pg_namespace n ON n.oid = c.relnamespace
    WHERE con.contype = 'f'
      AND con.confrelid = 'public.tenant'::regclass
      AND array_length(con.conkey, 1) = 1
      AND (SELECT a.attname FROM pg_attribute a
           WHERE a.attrelid = con.conrelid AND a.attnum = con.conkey[1]) = 'tenant_id'
      AND n.nspname IN (SELECT t.data_schema FROM public.tenant t);
    FOREACH statement IN ARRAY statements LOOP
        EXECUTE statement;
    END LOOP;
END $$;
