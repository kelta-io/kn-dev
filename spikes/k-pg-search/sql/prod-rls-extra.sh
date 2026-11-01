#!/usr/bin/env bash
# Production half, RLS extras on `spike_k` (clone copy). Needs two env files: SUPER_ENV
# (superuser, used only with -d spike_k) and APP_ENV (kn_spike_k_app, NOBYPASSRLS).
#   R0  fresh session, setting never set: rows visible
#   R7  role pinned to tenant A in tenant_db_role (kelta_pinned_tenant()): rows and tenants
#       visible with the setting = tenant B, = '' and unset
#   R8  split_bm25 statistics are per tenant: tenant C's best score for a term before and after
#       2,000 tenant-B rows with that term are added (the R12 test of the synthetic half)
set -euo pipefail
su() { (source "$SUPER_ENV"; psql -X -q -At -v ON_ERROR_STOP=1 -d spike_k "$@"); }
app() { (source "$APP_ENV"; psql -X -q -At -v ON_ERROR_STOP=1 -d spike_k "$@"); }
A=$(su -c "SELECT tenant_id FROM kspike.rls_tenants WHERE rk = 3")
B=$(su -c "SELECT tenant_id FROM kspike.rls_tenants WHERE rk = 1")
C=$(su -c "SELECT tenant_id FROM kspike.rls_tenants WHERE rk = 2")
echo "R0 unset setting: rows=$(app -c 'SELECT count(*) FROM kspike.si_full')"
su -c "INSERT INTO public.tenant_db_role (role_name, tenant_id) VALUES ('kn_spike_k_app', '$A')"
trap "su -c \"DELETE FROM public.tenant_db_role WHERE role_name = 'kn_spike_k_app'\"" EXIT
ownA=$(su -c "SELECT count(*) FROM kspike.si_full WHERE tenant_id = '$A'")
for setting in "'$B'" "''" "unset"; do
  if [[ $setting == unset ]]; then
    r=$(app -c "SELECT count(*) || ' rows, ' || count(DISTINCT tenant_id) || ' tenant(s), only A: ' || bool_and(tenant_id = '$A') FROM kspike.si_full")
    label="unset"
  else
    r=$(app <<SQL
BEGIN;
\\o /dev/null
SELECT set_config('app.current_tenant_id', $setting, true);
\\o
SELECT count(*) || ' rows, ' || count(DISTINCT tenant_id) || ' tenant(s), only A: ' || bool_and(tenant_id = '$A') FROM kspike.si_full;
COMMIT;
SQL
)
    [[ $setting == "''" ]] && label="empty" || label="tenant B"
  fi
  echo "R7 pinned to A, setting=$label: $r (A owns $ownA)"
done
# R8: a term tenant C has; best split_bm25 score for it as C, before and after the insert
W=$(su -c "SELECT term FROM kspike.rls_probe WHERE tenant_id = '$C' AND kind = 'shared' ORDER BY rn LIMIT 1")
score() { app <<SQL
BEGIN;
\\o /dev/null
SELECT set_config('app.current_tenant_id', '$C', true);
\\o

  WITH n AS MATERIALIZED (SELECT count(*)::float8 AS n, avg(length(tsv_split))::float8 AS avgdl FROM kspike.si_full),
       w AS MATERIALIZED (SELECT l.lex, ln(1 + (n.n - d.df + 0.5) / (d.df + 0.5)) AS idf
             FROM kspike.lexemes(kspike.split_q('$W')) l(lex) CROSS JOIN n
             CROSS JOIN LATERAL (SELECT count(*)::float8 AS df FROM kspike.si_full WHERE tsv_split @@ quote_literal(l.lex)::tsquery) d WHERE d.df > 0)
  SELECT round(max((SELECT sum(w.idf * u.tf * 2.2 / (u.tf + 1.2 * (0.25 + 0.75 * length(s.tsv_split) / greatest(n.avgdl, 1))))
         FROM w JOIN LATERAL (SELECT coalesce(array_length(x.positions, 1), 1)::float8 AS tf FROM unnest(s.tsv_split) x WHERE x.lexeme = w.lex) u ON true, n))::numeric, 6)
  FROM kspike.si_full s WHERE tsv_split @@ kspike.split_q('$W');
COMMIT;
SQL
}
before=$(score)
su -c "INSERT INTO kspike.si_full (tenant_id, collection_id, collection_name, record_id, display_value, search_content, tsv_split)
       SELECT '$B', 'r8', 'r8', 'r8-' || g, 'r8', '$W', to_tsvector('english', kspike.split('$W')) FROM generate_series(1, 2000) g"
after=$(score)
su -c "DELETE FROM kspike.si_full WHERE collection_id = 'r8'"
echo "R8 tenant C best split_bm25 score for its term: before=$before after 2,000 tenant-B rows=$after"
