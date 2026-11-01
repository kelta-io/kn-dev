#!/usr/bin/env bash
# The database and role contract of spec p1/02 (kn-core docs/schema.md → Roles and database).
# The postgres image runs it once, as the superuser, on an empty data directory. Roles are never
# created by a migration (C18): `kn migrate` checks this shape and refuses anything weaker.
set -euo pipefail

psql --no-psqlrc -v ON_ERROR_STOP=1 --username "$POSTGRES_USER" --dbname postgres \
  --set app_role="$APP_ROLE" --set app_password="$APP_PASSWORD" --set database="$APP_DATABASE" <<'SQL'
CREATE ROLE kn_platform NOLOGIN NOSUPERUSER BYPASSRLS NOCREATEROLE NOCREATEDB;
CREATE ROLE :"app_role" LOGIN NOINHERIT NOSUPERUSER NOBYPASSRLS NOCREATEROLE NOCREATEDB
       PASSWORD :'app_password';
GRANT kn_platform TO :"app_role";
CREATE DATABASE :"database" OWNER kn_platform;
SQL
