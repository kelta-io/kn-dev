#!/usr/bin/env bash
# Applies the reference Flyway migrations in version order with plain psql into database
# kn_spike, then the kelta-ai migrations, then the few prod tables that no worker/ai migration
# creates (scripts/extra-tables.sql). Flyway placeholder replacement is off in the reference
# (application.yml: placeholder-replacement: false), so the `${...}` strings in V169 are data.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=env.sh
source "$here/env.sh"
ref="${KN_REF:-/tmp/claude-1000/-home-craig-GitHub-emf/459fbf38-da6a-40ad-9d06-12714e4e8bf8/scratchpad/ref-kelta}"
mig="$ref/kelta-worker/src/main/resources/db/migration"
aimig="$ref/kelta-ai/src/main/resources/db/migration"

psqlc -d postgres -c "DROP DATABASE IF EXISTS kn_spike" -c "CREATE DATABASE kn_spike"
n=0
for f in $(ls "$mig" | grep -E '^V[0-9]+__.*\.sql$' | sort -V); do
  psqlc -d kn_spike -1 -f "$mig/$f" >/dev/null 2>&1 || { echo "FAILED: $f" >&2; psqlc -d kn_spike -1 -f "$mig/$f"; exit 1; }
  n=$((n + 1))
done
echo "applied $n worker migrations"
if [[ -d $aimig ]]; then
  n=0
  for f in $(ls "$aimig" | grep -E '^V[0-9]+__.*\.sql$' | sort -V); do
    psqlc -d kn_spike -1 -f "$aimig/$f" >/dev/null 2>&1 || { echo "FAILED: ai/$f" >&2; exit 1; }
    n=$((n + 1))
  done
  echo "applied $n kelta-ai migrations"
fi
psqlc -d kn_spike -1 -f "$here/extra-tables.sql" >/dev/null
psqlc -d kn_spike -At -c "select count(*) || ' public tables' from pg_tables where schemaname='public'"
