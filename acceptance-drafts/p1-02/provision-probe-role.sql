-- P1.02 — provisions the probe role the SQL drafts connect as.
--
-- Run once per stack, as a superuser:
--   psql -X -v ON_ERROR_STOP=1 -v probe_user=acc_probe -v probe_password='<secret>' \
--        -f provision-probe-role.sql
--
-- The probe role is a stand-in for the services' app role with a known password. Like the app
-- role it is NOSUPERUSER NOBYPASSRLS, so RLS applies to it. Unlike today's app role it has no
-- role default for app.current_tenant_id: a fresh probe session starts unbound, and every probe
-- binds its tenant explicitly (or tests the empty binding explicitly). It is never pinned.
-- It gets DML on the five tables the probes plant into, and nothing else.
\set ON_ERROR_STOP on

SELECT format('CREATE ROLE %I LOGIN', :'probe_user')
WHERE NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = :'probe_user') \gexec

SELECT format('ALTER ROLE %I LOGIN NOINHERIT NOSUPERUSER NOBYPASSRLS NOCREATEROLE NOCREATEDB PASSWORD %L',
              :'probe_user', :'probe_password') \gexec

SELECT format('ALTER ROLE %I RESET ALL', :'probe_user') \gexec

SELECT format('GRANT USAGE ON SCHEMA public TO %I', :'probe_user') \gexec

SELECT format('GRANT SELECT, INSERT, UPDATE, DELETE ON TABLE %I TO %I', t, :'probe_user')
FROM unnest(ARRAY['platform_user', 'collection', 'field', 'collection_version']) AS t
WHERE to_regclass(t) IS NOT NULL \gexec

-- Shared system email templates live in a module table on the new stack; probe it if present.
SELECT format('GRANT SELECT, UPDATE ON TABLE %I TO %I', t, :'probe_user')
FROM unnest(ARRAY['email_template']) AS t
WHERE to_regclass(t) IS NOT NULL \gexec

-- Never pinned: a pinned probe would pass the binding probes for the wrong reason.
SELECT format('DELETE FROM tenant_db_role WHERE role_name = %L', :'probe_user')
WHERE to_regclass('tenant_db_role') IS NOT NULL \gexec
