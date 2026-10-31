-- Run as the container superuser. The application role is a plain owner: no SUPERUSER,
-- no BYPASSRLS. It owns every collection table it creates, so only FORCE ROW LEVEL SECURITY
-- makes the policies apply to it (an owner is otherwise exempt).
CREATE ROLE kn_app LOGIN PASSWORD 'kn_app' NOSUPERUSER NOBYPASSRLS NOCREATEROLE NOCREATEDB;
CREATE DATABASE kn_spike OWNER kn_app;

-- Only for BypassPolicy::PlatformRole (the design alternative): a NOLOGIN role with BYPASSRLS
-- that the app role may switch to with SET LOCAL ROLE inside a PlatformTx. The app role never
-- holds BYPASSRLS itself, and the attribute is not inherited through membership.
CREATE ROLE kn_platform NOLOGIN NOSUPERUSER BYPASSRLS;
GRANT kn_platform TO kn_app;
\connect kn_spike
-- PG15 revoked CREATE on public from PUBLIC; the platform role creates PlatformRole tables.
GRANT USAGE, CREATE ON SCHEMA public TO kn_platform;
