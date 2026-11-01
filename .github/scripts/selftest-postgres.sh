#!/usr/bin/env bash
# Self-test of the `postgres: true` steps in rust-ci.yml (spec p1/02): runs the start step as
# the template does, checks what it exported and provisioned, logs in through PgBouncer as a
# role created afterwards (as the sqlx::test helpers do), then runs the stop step and checks
# nothing is left behind.
# Usage: selftest-postgres.sh <yq command...>   (e.g. "docker run -i --rm mikefarah/yq:4.54.1")
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
workflow="$here/../workflows/rust-ci.yml"
yq=("$@")
[ ${#yq[@]} -gt 0 ] || yq=(yq)

start=$("${yq[@]}" '.jobs.rust.steps[] | select(.id == "postgres") | .run' < "$workflow")
stop=$("${yq[@]}" '.jobs.rust.steps[] | select(.id == "postgres-stop") | .run' < "$workflow")
[ -n "$start" ] && [ -n "$stop" ] || { echo "FAIL could not extract the postgres steps"; exit 1; }
POSTGRES_IMAGE=$("${yq[@]}" '.env.POSTGRES_IMAGE' < "$workflow")
PGBOUNCER_IMAGE=$("${yq[@]}" '.env.PGBOUNCER_IMAGE' < "$workflow")
export POSTGRES_IMAGE PGBOUNCER_IMAGE

work=$(mktemp -d)
export GITHUB_OUTPUT="$work/output" GITHUB_ENV="$work/env"
: > "$GITHUB_OUTPUT"
: > "$GITHUB_ENV"
id=""
cleanup() {
  if [ -n "$id" ]; then ID=$id bash -c "$stop" > /dev/null 2>&1 || true; fi
  rm -rf "$work"
}
trap cleanup EXIT

failures=0
ok() { echo "PASS $1"; }
bad() { echo "FAIL $1"; failures=$((failures + 1)); }

bash -c "$start" && ok "start step succeeds" || bad "start step succeeds"
id=$(sed -n 's/^id=//p' "$GITHUB_OUTPUT")
[ -n "$id" ] || { echo "FAIL the start step wrote no id"; exit 1; }

database_url=$(sed -n 's/^DATABASE_URL=//p' "$GITHUB_ENV")
pgbouncer_url=$(sed -n 's/^PGBOUNCER_URL=//p' "$GITHUB_ENV")
[[ "$database_url" =~ ^postgres://postgres:[0-9a-f]{32}@[0-9.]+:[0-9]+/kn_test$ ]] \
  && ok "DATABASE_URL is the superuser on kn_test" || bad "DATABASE_URL is the superuser on kn_test"
[[ "$pgbouncer_url" =~ ^postgres://[0-9.]+:[0-9]+$ ]] \
  && ok "PGBOUNCER_URL is a host and port" || bad "PGBOUNCER_URL is a host and port"
grep -qx 'SQLX_OFFLINE=true' "$GITHUB_ENV" && ok "SQLX_OFFLINE is set" || bad "SQLX_OFFLINE is set"

psql() { docker exec -i "$id-pg" psql -v ON_ERROR_STOP=1 -U postgres -h 127.0.0.1 -tA "$@"; }
[ "$(psql -c "SELECT rolcanlogin, rolbypassrls, rolsuper FROM pg_roles WHERE rolname = 'kn_platform'")" = "f|t|f" ] \
  && ok "kn_platform is NOLOGIN BYPASSRLS NOSUPERUSER" || bad "kn_platform is NOLOGIN BYPASSRLS NOSUPERUSER"
[ "$(psql -c "SELECT pg_get_userbyid(datdba) FROM pg_database WHERE datname = 'kn_test'")" = "kn_platform" ] \
  && ok "kn_test is owned by kn_platform" || bad "kn_test is owned by kn_platform"
[ "$(psql -c "SELECT datcollate || '|' || datctype FROM pg_database WHERE datname = 'template1'")" = "C|C" ] \
  && ok "template1 has collation and ctype C" || bad "template1 has collation and ctype C"

psql -c "CREATE ROLE selftest_app LOGIN NOINHERIT PASSWORD 'selftest'" > /dev/null
via=$(docker exec "$id-pg" psql "postgres://selftest_app:selftest@$id-pgb:6432/kn_test" -tAc 'SELECT current_user' 2>&1 || true)
[ "$via" = "selftest_app" ] && ok "a role created later logs in through PgBouncer" \
  || bad "a role created later logs in through PgBouncer ($via)"

ID=$id bash -c "$stop" > /dev/null && ok "stop step succeeds" || bad "stop step succeeds"
left=$(docker ps -aq --filter "name=^$id-")
[ -z "$left" ] && ok "no container is left" || bad "no container is left ($left)"
docker network inspect "$id" > /dev/null 2>&1 && bad "the network is removed" || ok "the network is removed"
id=""

exit $((failures > 0))
