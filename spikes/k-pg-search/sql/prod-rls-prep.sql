-- Production half, RLS step 1 (superuser, `spike_k`). Builds the probe set for prod-rls.sql:
-- for every tenant T with indexed rows, up to 10 terms that occur ONLY in other tenants
-- (`foreign`) and up to 10 frequent terms T shares with other tenants (`shared`), plus the
-- expected per-tenant match counts computed as superuser with an explicit tenant filter.
-- The app role is created by hand first (password kept outside the repo), and dropped at the end:
--   CREATE ROLE kn_spike_k_app LOGIN NOSUPERUSER NOBYPASSRLS NOINHERIT PASSWORD '…';
--   GRANT CONNECT ON DATABASE spike_k TO kn_spike_k_app;
--   GRANT USAGE ON SCHEMA kspike, public TO kn_spike_k_app;
--   GRANT SELECT ON kspike.si_full, kspike.si_asis, public.search_index TO kn_spike_k_app;
\set ON_ERROR_STOP 1
DROP TABLE IF EXISTS kspike.rls_tenants, kspike.rls_probe, kspike.rls_expect, kspike.rls_result;
CREATE TABLE kspike.rls_tenants AS
SELECT tenant_id, row_number() OVER (ORDER BY count(*) DESC) AS rk, count(*) AS n
FROM kspike.si_full WHERE search_content <> '' GROUP BY tenant_id;

CREATE TEMP TABLE lex AS
SELECT tenant_id, x.lexeme AS lex, count(*) AS ndoc
FROM kspike.si_full, unnest(tsv_split) x WHERE length(x.lexeme) >= 3 AND x.lexeme ~ '^[a-z]+$'
GROUP BY 1, 2;
CREATE INDEX ON lex (lex);

CREATE TABLE kspike.rls_probe AS
SELECT * FROM (
  SELECT t.tenant_id, l.lex AS term, 'foreign' AS kind,
         row_number() OVER (PARTITION BY t.tenant_id ORDER BY l.ndoc DESC, l.lex) rn
  FROM kspike.rls_tenants t
  JOIN (SELECT lex, sum(ndoc) ndoc FROM lex GROUP BY lex) l
    ON NOT EXISTS (SELECT 1 FROM lex m WHERE m.tenant_id = t.tenant_id AND m.lex = l.lex)
) f WHERE rn <= 10
UNION ALL
SELECT * FROM (
  SELECT l.tenant_id, l.lex, 'shared',
         row_number() OVER (PARTITION BY l.tenant_id ORDER BY l.ndoc DESC, l.lex) rn
  FROM lex l WHERE EXISTS (SELECT 1 FROM lex m WHERE m.lex = l.lex AND m.tenant_id <> l.tenant_id)
) s WHERE rn <= 10;

-- Expected counts: the tenant's own matches, explicit filter, no RLS (superuser).
CREATE TABLE kspike.rls_expect AS
SELECT p.tenant_id, p.term, p.kind,
       (SELECT count(*) FROM kspike.si_full f WHERE f.tenant_id = p.tenant_id AND f.tsv_split @@ kspike.split_q(p.term)) AS own_full,
       (SELECT count(*) FROM public.search_index s WHERE s.tenant_id = p.tenant_id
          AND s.search_vector @@ to_tsquery('simple', kspike.build_ts_query(p.term))) AS own_today,
       (SELECT count(*) FROM kspike.si_full f WHERE f.tenant_id <> p.tenant_id AND f.tsv_split @@ kspike.split_q(p.term)) AS foreign_full
FROM kspike.rls_probe p;

CREATE TABLE kspike.rls_result (check_id text, tenant_rk int, term text, kind text, variant text,
                                rows_seen bigint, foreign_rows bigint, expected bigint, ok bool);
GRANT SELECT ON kspike.rls_tenants, kspike.rls_probe, kspike.rls_expect TO kn_spike_k_app;
GRANT INSERT, SELECT, DELETE ON kspike.rls_result TO kn_spike_k_app;
SELECT kind, count(*) probes, count(DISTINCT tenant_id) tenants, sum(foreign_full) foreign_matches_available
FROM kspike.rls_expect GROUP BY 1;
