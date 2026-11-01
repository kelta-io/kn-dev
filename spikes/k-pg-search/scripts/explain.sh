#!/usr/bin/env bash
# EXPLAIN ANALYZE of the search queries under each policy shape. Writes out/explain.txt and
# out/explain-summary.txt. Leaves si_ts with the reference pair and si_bm25 with the single
# tenant policy (the shape the latency benchmark uses).
source "$(dirname "$0")/lib.sh"
big="$(app_psql -At -c "SELECT id FROM mt.tenants WHERE n = 1")"
small="$(app_psql -At -c "SELECT id FROM mt.tenants WHERE n = 700")"
BYPASS="CREATE POLICY admin_bypass ON mt.%s USING ((current_setting('app.current_tenant_id'::text, true) = ''::text))"
set_shape() { # reference | single
  for t in si_ts si_bm25; do
    su_psql -c "DROP POLICY IF EXISTS admin_bypass ON mt.$t" >/dev/null
    [[ $1 == reference ]] && su_psql -c "$(printf "$BYPASS" "$t")" >/dev/null
  done
  return 0
}
run() { kpsql "$K_PG" "$1" -v policy="$2" -v tid="$3" -v word="$4" < "$K_ROOT/sql/explain.sql"; }
{
  for w in cells hypercholesterolemia; do
    run postgres "none (superuser, RLS bypassed)" "$big" "$w"
  done
  set_shape reference
  for w in cells hypercholesterolemia; do
    run kn_app "reference pair (tenant_isolation OR admin_bypass)" "$big" "$w"
    run kn_app "reference pair (tenant_isolation OR admin_bypass)" "$small" "$w"
  done
  set_shape single
  for w in cells hypercholesterolemia; do
    run kn_app "single policy (role split, spike a 5.2)" "$big" "$w"
    run kn_app "single policy (role split, spike a 5.2)" "$small" "$w"
  done
} > "$K_OUT/explain.txt" 2>&1
# leave si_ts as today (reference pair), si_bm25 on the single policy
su_psql -c "$(printf "$BYPASS" si_ts)" >/dev/null
grep -E '^(####|---)|Custom Scan|Seq Scan|Index Scan|Bitmap Index Scan|Exec Method|Execution Time|^ERROR' \
  "$K_OUT/explain.txt" | sed -E 's/\(actual time=[^)]*\)//; s/^ +//' > "$K_OUT/explain-summary.txt"
cat "$K_OUT/explain-summary.txt"
