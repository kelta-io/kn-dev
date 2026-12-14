#!/usr/bin/env bash
# The operator's step of spec p2/18-clock-source-contract §6: the postgres image runs it once, as
# the superuser, after compose/postgres/10-kelta-next.sh made the database and the roles. The
# application roles get EXECUTE on the one function and nothing that could replace it.
# kn_org_root holds exactly the app role's privileges, which `kn bootstrap` checks (spec p9/03 R6).
set -euo pipefail

psql --no-psqlrc -v ON_ERROR_STOP=1 --username "$POSTGRES_USER" --dbname "$APP_DATABASE" \
  --set app_role="$APP_ROLE" <<'SQL'
CREATE SCHEMA kn_infra AUTHORIZATION postgres;
CREATE EXTENSION kn_rate_clock SCHEMA kn_infra;
REVOKE ALL ON SCHEMA kn_infra FROM PUBLIC;
GRANT USAGE ON SCHEMA kn_infra TO :"app_role", kn_org_root, kn_platform;
GRANT EXECUTE ON FUNCTION kn_infra.rate_clock_sample_v1() TO :"app_role", kn_org_root, kn_platform;
SQL
