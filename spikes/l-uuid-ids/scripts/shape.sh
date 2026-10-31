#!/usr/bin/env bash
# Prints the synthetic database's shape next to the prod targets (markdown).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=env.sh
source "$here/env.sh"
db="${1:-kn_spike}"
q() { psql -v ON_ERROR_STOP=1 -d "$db" -qAt -F ' | ' "$@"; }

echo "# Synthetic shape ($db) vs prod"
echo
echo "| scope | tables | MB | varchar(36) cols | uuid cols | FKs | policies |"
echo "|---|---|---|---|---|---|---|"
q -c "
WITH t AS (
  SELECT c.oid, n.nspname,
         CASE WHEN n.nspname = 'public' THEN 'public' ELSE 'tenant' END AS scope
  FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
  WHERE c.relkind = 'r' AND (n.nspname = 'public' OR n.nspname LIKE 'tn\_%'))
SELECT '| synthetic ' || scope, count(*),
       round(sum(pg_total_relation_size(oid)) / 1048576.0),
       (SELECT count(*) FROM pg_attribute a JOIN t t2 ON t2.oid = a.attrelid WHERE t2.scope = t.scope AND a.attnum > 0 AND NOT a.attisdropped AND format_type(a.atttypid, a.atttypmod) = 'character varying(36)'),
       (SELECT count(*) FROM pg_attribute a JOIN t t2 ON t2.oid = a.attrelid WHERE t2.scope = t.scope AND a.attnum > 0 AND NOT a.attisdropped AND a.atttypid = 'uuid'::regtype),
       (SELECT count(*) FROM pg_constraint k JOIN t t2 ON t2.oid = k.conrelid WHERE t2.scope = t.scope AND k.contype = 'f'),
       (SELECT count(*) FROM pg_policy p JOIN t t2 ON t2.oid = p.polrelid WHERE t2.scope = t.scope) || ' |'
FROM t GROUP BY scope ORDER BY scope"
echo "| prod public | 154 | 5,967 | 497 | 9 | 219 | $(awk -F'|' 'NF == 8 && $1 != "relname" {s += $8} END {print s}' "$here/../prod-shape/spike-l-prod-tables.psv") |"
echo "| prod tenant | 1,255 | 315 | 5,280 | 0 | n/a | 0 |"
echo
echo "Ten biggest public tables:"
echo
echo "| table | prod rows | synth rows | prod MB | synth MB | prod idx MB | synth idx MB |"
echo "|---|---|---|---|---|---|---|"
q -c "
SELECT '| ' || t.relname, t.est_rows, c.reltuples::bigint, t.total_mb,
       round(pg_total_relation_size(c.oid) / 1048576.0), t.idx_mb,
       round(pg_indexes_size(c.oid) / 1048576.0) || ' |'
FROM spike.target t JOIN pg_class c ON c.oid = format('public.%I', t.relname)::regclass
ORDER BY t.total_mb DESC, t.est_rows DESC LIMIT 10"
echo
echo "Non-UUID varchar(36) values in public (prod: 14 columns):"
echo
echo "| column | non-null | not a UUID |"
echo "|---|---|---|"
q -c "SELECT '| ' || rel || '.' || col, nonnull, not_uuid || ' |' FROM spike.scan_nonuuid('public') WHERE not_uuid > 0 ORDER BY not_uuid DESC, rel"
echo
q -c "SELECT 'public: ' || sum(nonnull) || ' non-null varchar(36) values (prod 2,815,844)' FROM spike.scan_nonuuid('public')"
q -c "SELECT 'tenant schemas: ' || sum(nonnull) || ' non-null varchar(36) values (prod 745,834), ' || sum(not_uuid) || ' not UUID' FROM spike.scan_nonuuid('tn\_%')"
