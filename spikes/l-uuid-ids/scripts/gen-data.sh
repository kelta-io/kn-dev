#!/usr/bin/env bash
# Builds the production-shaped template database kn_spike: schema (apply-schema.sh), public
# data (gen-public.sql), per-tenant schemas (gen-tenant.sql), conversion library (lib.sql),
# benchmark samples (bench-setup.sql), then VACUUM ANALYZE + CHECKPOINT.
# Writes a size/shape summary to results/shape.md.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(dirname "$here")"
# shellcheck source=env.sh
source "$here/env.sh"
pad="${KN_TENANT_PAD:-900}"

"$here/apply-schema.sh"

psqlc -d kn_spike -c "CREATE SCHEMA spike" \
      -c "CREATE TABLE spike.target (relname text PRIMARY KEY, est_rows bigint, total_mb int, idx_mb int, v36 int, fks_out int, fks_in int, policies int)"
awk -F'|' 'NF == 8 && $1 != "relname"' "$root/prod-shape/spike-l-prod-tables.psv" \
  | psqlc -d kn_spike -c "\\copy spike.target FROM STDIN WITH (FORMAT csv, DELIMITER '|')"

echo "== public data"
t0=$SECONDS
psqlc -d kn_spike -f "$here/gen-public.sql"
echo "public data: $((SECONDS - t0)) s"
psqlc -d kn_spike -At -c "SELECT 'fill errors: ' || count(*) FROM spike.fill_log WHERE err IS NOT NULL"
psqlc -d kn_spike -At -c "SELECT rel || ': ' || err FROM spike.fill_log WHERE err IS NOT NULL"

echo "== tenant schemas (pad $pad)"
t0=$SECONDS
psqlc -d kn_spike -v pad="$pad" -f "$here/gen-tenant.sql"
echo "tenant data: $((SECONDS - t0)) s"

psqlc -d kn_spike -f "$here/lib.sql"
psqlc -d kn_spike -f "$here/bench-setup.sql"

psqlc -d kn_spike -f "$here/expect.sql"

# REINDEX so "before" indexes are freshly built like the ones a rewrite produces; otherwise
# the size comparison would credit the conversion with removing random-insert page splits.
echo "== reindex + vacuum analyze + checkpoint"
t0=$SECONDS
psqlc -d kn_spike -c "REINDEX DATABASE kn_spike" -c "VACUUM (ANALYZE)" -c "CHECKPOINT"
echo "reindex+vacuum: $((SECONDS - t0)) s"
"$here/shape.sh" kn_spike > "$root/results/shape.md"
cat "$root/results/shape.md"
