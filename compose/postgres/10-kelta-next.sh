#!/usr/bin/env bash
# The database and role contract of spec p1/02 (kn-core docs/schema.md → Roles and database).
# The postgres image runs it once, as the superuser, on an empty data directory. Roles are never
# created by a migration (C18): `kn migrate` checks this shape and refuses anything weaker.
# The database uses collation and ctype C, the production cluster's default (spec p1/08 X10):
# text sorts and compares byte-wise on every install. A change here needs `docker compose down -v`.
set -euo pipefail

psql --no-psqlrc -v ON_ERROR_STOP=1 --username "$POSTGRES_USER" --dbname postgres \
  --set app_role="$APP_ROLE" --set app_password="$APP_PASSWORD" --set database="$APP_DATABASE" <<'SQL'
CREATE ROLE kn_platform NOLOGIN NOSUPERUSER BYPASSRLS NOCREATEROLE NOCREATEDB;
-- The org tree's root role (kn-dev spec p9/03 R3, R5): a root binding takes it with SET LOCAL
-- ROLE. NOBYPASSRLS and not a member of the app role, so only tenant_isolation and its own write
-- checks apply; `kn migrate` mirrors the app role's grants to it.
CREATE ROLE kn_org_root NOLOGIN NOSUPERUSER NOBYPASSRLS NOINHERIT NOCREATEROLE NOCREATEDB;
-- The read-only analytics role (kn-dev spec p10/17 R21, R22): NOLOGIN, a member of no role, owns
-- nothing, read-only by default. An operator creates a login and grants it this role; `kn migrate`
-- checks the shape. Its settings are the cluster's, so a replica carries them.
CREATE ROLE kn_analytics_reader NOLOGIN NOSUPERUSER NOBYPASSRLS NOINHERIT NOCREATEROLE NOCREATEDB NOREPLICATION;
ALTER ROLE kn_analytics_reader SET default_transaction_read_only = on;
ALTER ROLE kn_analytics_reader SET statement_timeout = '300s';
ALTER ROLE kn_analytics_reader SET idle_in_transaction_session_timeout = '60s';
ALTER ROLE kn_analytics_reader SET lock_timeout = '10s';
CREATE ROLE :"app_role" LOGIN NOINHERIT NOSUPERUSER NOBYPASSRLS NOCREATEROLE NOCREATEDB
       PASSWORD :'app_password';
GRANT kn_platform TO :"app_role";
GRANT kn_org_root TO :"app_role";
CREATE DATABASE :"database" OWNER kn_platform
       TEMPLATE template0 ENCODING 'UTF8' LC_COLLATE 'C' LC_CTYPE 'C';
SQL

# Extensions the platform needs (kn-dev spec p2/48 R8): btree_gist, for a range key's exclusion
# constraint. `kn migrate` creates it too when it is missing (a trusted extension); a database
# whose server lacks the contrib package fails `kn migrate`'s check and never serves.
psql --no-psqlrc -v ON_ERROR_STOP=1 --username "$POSTGRES_USER" --dbname "$APP_DATABASE" <<'SQL'
CREATE EXTENSION IF NOT EXISTS btree_gist;
SQL
