-- Run as the container superuser against the `postgres` database.
-- Same role shape as spike (a): the application role owns its tables and has no SUPERUSER
-- and no BYPASSRLS, so only FORCE ROW LEVEL SECURITY makes the policies apply to it.
CREATE ROLE kn_app LOGIN PASSWORD 'kn_app' NOSUPERUSER NOBYPASSRLS NOCREATEROLE NOCREATEDB;
CREATE ROLE kn_platform NOLOGIN NOSUPERUSER BYPASSRLS;
GRANT kn_platform TO kn_app;
CREATE ROLE kn_repl LOGIN REPLICATION PASSWORD 'kn_repl';
CREATE DATABASE kn_spike OWNER kn_app;
\connect kn_spike
-- pg_search >= 0.25 needs pgvector; CASCADE would create it too, but be explicit.
CREATE EXTENSION vector;
CREATE EXTENSION pg_search;
GRANT USAGE, CREATE ON SCHEMA public TO kn_platform;
SELECT extname, extversion FROM pg_extension WHERE extname IN ('vector', 'pg_search') ORDER BY 1;
SELECT version();
