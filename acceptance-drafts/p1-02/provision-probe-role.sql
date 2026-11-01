-- P1.02 — provisions the probe role rls-isolation.sh reads as.
--
-- Run once per stack, as a superuser, on the Kelta Next database, after `kn-migrate` has run:
--   psql -X -v ON_ERROR_STOP=1 -v probe_user=acc_probe -v probe_password='<secret>' \
--        -f provision-probe-role.sql
-- Re-running it is safe; it resets the role to the shape below.
--
-- The probe role stands in for the services' app role with a known password. Like the app role
-- it is NOSUPERUSER NOBYPASSRLS, so RLS applies to it, and it is not pinned, so it follows its
-- binding. Unlike the app role it holds no role membership: it is not a member of kn_platform,
-- so it can never SET ROLE out of RLS. It has no role default for app.current_tenant_id and
-- reads only: SELECT on every table, nothing else.
\set ON_ERROR_STOP on

SELECT format('CREATE ROLE %I', :'probe_user')
WHERE NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = :'probe_user') \gexec

SELECT format('ALTER ROLE %I LOGIN NOINHERIT NOSUPERUSER NOBYPASSRLS NOCREATEROLE NOCREATEDB NOREPLICATION PASSWORD %L',
              :'probe_user', :'probe_password') \gexec

SELECT format('ALTER ROLE %I RESET ALL', :'probe_user') \gexec

-- No membership of any role (kn_platform, the app role, predefined roles).
SELECT format('REVOKE %I FROM %I', r.rolname, :'probe_user')
FROM pg_auth_members m JOIN pg_roles r ON r.oid = m.roleid
WHERE m.member = (SELECT oid FROM pg_roles WHERE rolname = :'probe_user') \gexec

SELECT format('GRANT CONNECT ON DATABASE %I TO %I', current_database(), :'probe_user') \gexec

-- Read access to every schema and table that exists now ...
SELECT format('GRANT USAGE ON SCHEMA %I TO %I', n.nspname, :'probe_user'),
       format('GRANT SELECT ON ALL TABLES IN SCHEMA %I TO %I', n.nspname, :'probe_user')
FROM pg_namespace n
WHERE n.nspname NOT LIKE 'pg\_%' AND n.nspname <> 'information_schema' \gexec

-- ... and to those later migrations create (they run as kn_platform), without a re-run.
SELECT format('ALTER DEFAULT PRIVILEGES FOR ROLE kn_platform GRANT SELECT ON TABLES TO %I', :'probe_user'),
       format('ALTER DEFAULT PRIVILEGES FOR ROLE kn_platform GRANT USAGE ON SCHEMAS TO %I', :'probe_user') \gexec
