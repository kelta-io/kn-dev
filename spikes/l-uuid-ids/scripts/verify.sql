-- Post-conversion checks. Prints one line per check; any 'FAIL' line fails the run.
\set ON_ERROR_STOP 1
\pset footer off
\pset tuples_only on
\pset format unaligned

SELECT CASE WHEN count(*) = 0 THEN 'ok' ELSE 'FAIL' END || ': varchar(36) columns left = ' || count(*)
FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid JOIN pg_namespace n ON n.oid = c.relnamespace
WHERE c.relkind = 'r' AND (n.nspname = 'public' OR n.nspname LIKE 'tn\_%') AND a.attnum > 0 AND NOT a.attisdropped
  AND format_type(a.atttypid, a.atttypmod) = 'character varying(36)';

SELECT 'info: uuid columns now = ' || count(*) || ' (public ' || count(*) FILTER (WHERE n.nspname = 'public') || ')'
FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid JOIN pg_namespace n ON n.oid = c.relnamespace
WHERE c.relkind = 'r' AND (n.nspname = 'public' OR n.nspname LIKE 'tn\_%') AND a.attnum > 0 AND NOT a.attisdropped
  AND a.atttypid = 'uuid'::regtype;

SELECT CASE WHEN count(*) = (SELECT n FROM spike.expect WHERE what = 'fks') THEN 'ok' ELSE 'FAIL' END
       || ': FKs = ' || count(*) || ', all validated = ' || bool_and(convalidated)
FROM pg_constraint k JOIN pg_namespace n ON n.oid = k.connamespace
WHERE k.contype = 'f' AND (n.nspname = 'public' OR n.nspname LIKE 'tn\_%');

SELECT CASE WHEN count(*) = (SELECT n FROM spike.expect WHERE what = 'policies') THEN 'ok' ELSE 'FAIL' END || ': policies = ' || count(*)
FROM pg_policy p JOIN pg_class c ON c.oid = p.polrelid WHERE c.relnamespace = 'public'::regnamespace;

SELECT CASE WHEN count(*) = (SELECT n FROM spike.expect WHERE what = 'rls_tables') THEN 'ok' ELSE 'FAIL' END || ': tables with RLS enabled+forced = ' || count(*)
FROM pg_class c WHERE c.relnamespace = 'public'::regnamespace AND c.relkind = 'r' AND c.relrowsecurity AND c.relforcerowsecurity;

SELECT CASE WHEN count(*) = (SELECT n FROM spike.expect WHERE what = 'indexes') THEN 'ok' ELSE 'FAIL' END || ': indexes = ' || count(*)
FROM pg_index i JOIN pg_class c ON c.oid = i.indrelid JOIN pg_namespace n ON n.oid = c.relnamespace
WHERE n.nspname = 'public' OR n.nspname LIKE 'tn\_%';

DO $$
DECLARE r record; n bigint; bad int := 0;
BEGIN
  FOR r IN SELECT * FROM spike.rowcount LOOP
    EXECUTE format('SELECT count(*) FROM %s', r.rel) INTO n;
    IF n <> r.n THEN bad := bad + 1; RAISE WARNING 'row count % : % -> %', r.rel, r.n, n; END IF;
  END LOOP;
  RAISE WARNING '%: row counts equal on % tables', CASE WHEN bad = 0 THEN 'ok' ELSE 'FAIL' END, (SELECT count(*) FROM spike.rowcount);
END $$;

SELECT 'info: id map ' || string_agg(old || ' -> ' || new, ', ' ORDER BY old) FROM spike.id_map;
SELECT 'info: legacy actor values kept = ' || count(*) FROM public.kn_legacy_id_value;
SELECT CASE WHEN count(*) = 17 THEN 'ok' ELSE 'FAIL' END || ': email_template system rows (nil tenant) = ' || count(*)
FROM email_template WHERE tenant_id::text = '00000000-0000-0000-0000-000000000000';
SELECT CASE WHEN count(*) = 0 THEN 'ok' ELSE 'FAIL' END || ': search_index trigger present = ' || (1 - count(*))
FROM (SELECT 1 WHERE NOT EXISTS (SELECT 1 FROM pg_trigger WHERE tgname = 'trig_search_index_vector')) x;

-- RLS as the app role: tenant binding sees only its rows; shared system email templates stay visible
SET ROLE kn_app;
BEGIN;
SELECT set_config('app.current_tenant_id', (SELECT tenant_id::text FROM spike.sample WHERE n = 1), true);
SELECT CASE WHEN count(*) > 0 AND count(*) = count(*) FILTER (WHERE tenant_id::text = current_setting('app.current_tenant_id')) THEN 'ok' ELSE 'FAIL' END
       || ': RLS setup_audit_trail as tenant sees ' || count(*) || ' own rows only' FROM setup_audit_trail;
SELECT CASE WHEN count(*) FILTER (WHERE tenant_id::text = '00000000-0000-0000-0000-000000000000') = 17 THEN 'ok' ELSE 'FAIL' END
       || ': RLS email_template as tenant sees ' || count(*) FILTER (WHERE tenant_id::text = '00000000-0000-0000-0000-000000000000') || ' system rows' FROM email_template;
SELECT CASE WHEN count(*) > 0 THEN 'ok' ELSE 'FAIL' END || ': RLS flow_step_log child policy as tenant sees ' || count(*) || ' rows'
FROM flow_step_log WHERE execution_id = (SELECT exec_id FROM spike.sample WHERE n = 1);
COMMIT;
BEGIN;
SELECT set_config('app.current_tenant_id', 'not-a-uuid', true);
\set ON_ERROR_STOP 0
SELECT 'info: non-UUID binding reads ' || count(*) || ' rows (no error)' FROM setup_audit_trail;
\set ON_ERROR_STOP 1
ROLLBACK;
RESET ROLE;
