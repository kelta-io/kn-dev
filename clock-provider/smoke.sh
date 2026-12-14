#!/usr/bin/env bash
# Builds the image and proves the ABI on a fresh cluster: `smoke.sh [image tag] [docker build flags]`.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
image="${1:-kn-postgres-clock:smoke}"
shift || true
name="kn-clock-smoke-$$"

docker build -t "$image" "$@" "$here"
trap 'docker rm -f "$name" >/dev/null 2>&1 || true' EXIT
docker create --name "$name" -e POSTGRES_PASSWORD=postgres -e APP_ROLE=kn_app -e APP_PASSWORD=app \
  -e APP_DATABASE=kelta_next --stop-timeout 2 "$image" >/dev/null
tmp="$(mktemp -d)"
trap 'docker rm -f "$name" >/dev/null 2>&1 || true; rm -rf "$tmp"' EXIT
cp "$here/../compose/postgres/10-kelta-next.sh" "$tmp/"
docker cp "$tmp/10-kelta-next.sh" "$name:/docker-entrypoint-initdb.d/10-kelta-next.sh"
docker start "$name" >/dev/null
for _ in $(seq 1 60); do
  if docker exec "$name" pg_isready -h 127.0.0.1 -U postgres -d kelta_next >/dev/null 2>&1; then
    break
  fi
  sleep 1
done

query() {
  docker exec -e PGPASSWORD=app "$name" psql --no-psqlrc -h 127.0.0.1 -U kn_app -d kelta_next -Atc "$1"
}

first="$(query "SELECT tick_ns FROM kn_infra.rate_clock_sample_v1()")"
second="$(query "SELECT tick_ns FROM kn_infra.rate_clock_sample_v1()")"
(( second > first )) || { echo "the tick did not advance: $first then $second" >&2; exit 1; }
row="$(query "SELECT abi_version, supported, healthy, length(boot_id), resolution_ns > 0, drift_ppm
              FROM kn_infra.rate_clock_sample_v1()")"
[[ "$row" == "1|t|t|36|t|1000" ]] || { echo "unexpected sample: $row" >&2; exit 1; }
if query "CREATE OR REPLACE FUNCTION kn_infra.rate_clock_sample_v1() RETURNS integer LANGUAGE sql AS 'SELECT 1'" 2>/dev/null; then
  echo "the application role replaced the function" >&2
  exit 1
fi
roles="$(query "SELECT has_schema_privilege('kn_org_root', 'kn_infra', 'USAGE'),
              has_function_privilege('kn_org_root', 'kn_infra.rate_clock_sample_v1()', 'EXECUTE')")"
[[ "$roles" == "t|t" ]] || { echo "kn_org_root lacks the app role's grants: $roles" >&2; exit 1; }
echo "kn_rate_clock: ok"
