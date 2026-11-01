-- Snapshot of the template's shape, compared by verify.sql after each conversion.
\set ON_ERROR_STOP 1
DROP TABLE IF EXISTS spike.expect;
CREATE TABLE spike.expect (what text PRIMARY KEY, n bigint);
INSERT INTO spike.expect
SELECT 'fks', count(*) FROM pg_constraint k JOIN pg_namespace n ON n.oid = k.connamespace
WHERE k.contype = 'f' AND (n.nspname = 'public' OR n.nspname LIKE 'tn\_%');
INSERT INTO spike.expect
SELECT 'policies', count(*) FROM pg_policy p JOIN pg_class c ON c.oid = p.polrelid WHERE c.relnamespace = 'public'::regnamespace;
INSERT INTO spike.expect
SELECT 'rls_tables', count(*) FROM pg_class c
WHERE c.relnamespace = 'public'::regnamespace AND c.relkind = 'r' AND c.relrowsecurity AND c.relforcerowsecurity;
-- +1: kn_legacy_id_value's primary key, created by the conversion
INSERT INTO spike.expect
SELECT 'indexes', count(*) + 1 FROM pg_index i JOIN pg_class c ON c.oid = i.indrelid JOIN pg_namespace n ON n.oid = c.relnamespace
WHERE n.nspname = 'public' OR n.nspname LIKE 'tn\_%';

DROP TABLE IF EXISTS spike.rowcount;
CREATE TABLE spike.rowcount (rel text PRIMARY KEY, n bigint);
DO $$
DECLARE r record; n bigint;
BEGIN
  FOR r IN SELECT format('%I.%I', nspname, relname) AS rel FROM pg_class c JOIN pg_namespace s ON s.oid = c.relnamespace
           WHERE c.relkind = 'r' AND (s.nspname = 'public' OR s.nspname LIKE 'tn\_%') LOOP
    EXECUTE format('SELECT count(*) FROM %s', r.rel) INTO n;
    INSERT INTO spike.rowcount VALUES (r.rel, n);
  END LOOP;
END $$;
