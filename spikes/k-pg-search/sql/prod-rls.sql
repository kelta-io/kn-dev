-- Production half, RLS step 2. Run as kn_spike_k_app (LOGIN, NOSUPERUSER, NOBYPASSRLS) against
-- `spike_k`. Tables carry prod's exact policy pair (tenant_isolation + admin_bypass, with
-- kelta_pinned_tenant()), ENABLE + FORCE. The tenant is bound per probe with
-- set_config('app.current_tenant_id', T, true), i.e. SET LOCAL, as the worker does.
--   R1  tuned query (split_or), RLS only, no tenant filter: every row seen is T's, and the
--       count equals T's own matches computed as superuser (nothing hidden, nothing extra)
--   R2  the same with the full ranked statement (ORDER BY ts_rank, LIMIT 100)
--   R3  tuned query bound to T with an explicit filter for another tenant U that has matches: 0
--   R4  today's query on public.search_index, RLS only: T's rows only, count = expected
--   R5  split_bm25 (IDF from in-query counts), RLS only: top 100 all T's
--   R6  `''` (a reset/recycled session): admin_bypass applies -> every tenant's rows (by design)
--   Pass -v skip_r1_r4=1 to rerun only R5/R6.
\set ON_ERROR_STOP 1
\if :{?skip_r1_r4}
\else
DELETE FROM kspike.rls_result WHERE check_id IN ('R1', 'R2', 'R3', 'R4');
DO $$
DECLARE p record; u text; n bigint; nf bigint; tq tsquery; v_rk int;
BEGIN
  FOR p IN SELECT e.*, t.rk FROM kspike.rls_expect e JOIN kspike.rls_tenants t USING (tenant_id) LOOP
    PERFORM set_config('app.current_tenant_id', p.tenant_id, true);
    tq := kspike.split_q(p.term);
    -- R1
    SELECT count(*), count(*) FILTER (WHERE tenant_id <> p.tenant_id) INTO n, nf
    FROM kspike.si_full WHERE tsv_split @@ tq;
    INSERT INTO kspike.rls_result VALUES ('R1', p.rk, p.term, p.kind, 'split_or', n, nf, p.own_full, nf = 0 AND n = p.own_full);
    -- R2
    SELECT count(*), count(*) FILTER (WHERE tenant_id <> p.tenant_id) INTO n, nf FROM (
      SELECT tenant_id FROM kspike.si_full WHERE tsv_split @@ tq
      ORDER BY ts_rank(tsv_split, tq, 1) DESC, collection_name, record_id LIMIT 100) x;
    INSERT INTO kspike.rls_result VALUES ('R2', p.rk, p.term, p.kind, 'split_or ranked', n, nf, least(p.own_full, 100), nf = 0 AND n = least(p.own_full, 100));
    -- R3: another tenant that does have matches for this term (the harness reads
    -- rls_expect/rls_tenants, which hold no record data)
    SELECT e2.tenant_id INTO u FROM kspike.rls_expect e2
     WHERE e2.term = p.term AND e2.tenant_id <> p.tenant_id AND e2.own_full > 0 LIMIT 1;
    IF u IS NULL AND p.foreign_full > 0 THEN
      SELECT t2.tenant_id INTO u FROM kspike.rls_tenants t2 WHERE t2.tenant_id <> p.tenant_id ORDER BY t2.rk LIMIT 1;
    END IF;
    IF u IS NOT NULL THEN
      SELECT count(*) INTO n FROM kspike.si_full WHERE tenant_id = u AND tsv_split @@ tq;
      INSERT INTO kspike.rls_result VALUES ('R3', p.rk, p.term, p.kind, 'split_or, filter = other tenant', n, n, 0, n = 0);
    END IF;
    -- R4
    SELECT count(*), count(*) FILTER (WHERE tenant_id <> p.tenant_id) INTO n, nf
    FROM public.search_index WHERE search_vector @@ to_tsquery('simple', kspike.build_ts_query(p.term));
    INSERT INTO kspike.rls_result VALUES ('R4', p.rk, p.term, p.kind, 'today (search_index)', n, nf, p.own_today, nf = 0 AND n = p.own_today);
  END LOOP;
END $$;

\endif
-- R5: split_bm25 for each tenant's top shared terms (the in-query df counts run under RLS too)
DELETE FROM kspike.rls_result WHERE check_id IN ('R5', 'R6');
DO $$
DECLARE p record; n bigint; nf bigint;
BEGIN
  FOR p IN SELECT e.*, t.rk FROM kspike.rls_expect e JOIN kspike.rls_tenants t USING (tenant_id)
           WHERE e.kind = 'shared' LOOP
    PERFORM set_config('app.current_tenant_id', p.tenant_id, true);
    EXECUTE format($q$
      WITH n AS MATERIALIZED (SELECT count(*)::float8 AS n, avg(length(tsv_split))::float8 AS avgdl FROM kspike.si_full),
           w AS MATERIALIZED (SELECT l.lex, ln(1 + (n.n - d.df + 0.5) / (d.df + 0.5)) AS idf
                 FROM kspike.lexemes(kspike.split_q(%1$L)) l(lex) CROSS JOIN n
                 CROSS JOIN LATERAL (SELECT count(*)::float8 AS df FROM kspike.si_full
                                     WHERE tsv_split @@ quote_literal(l.lex)::tsquery) d WHERE d.df > 0),
           hits AS (
             SELECT tenant_id, (SELECT sum(w.idf * u.tf * 2.2 / (u.tf + 1.2 * (0.25 + 0.75 * length(s.tsv_split) / greatest(n.avgdl, 1))))
                                FROM w JOIN LATERAL (SELECT coalesce(array_length(x.positions, 1), 1)::float8 AS tf
                                                     FROM unnest(s.tsv_split) x WHERE x.lexeme = w.lex) u ON true, n) AS score
             FROM kspike.si_full s WHERE tsv_split @@ kspike.split_q(%1$L)
             ORDER BY score DESC LIMIT 100)
      SELECT count(*), count(*) FILTER (WHERE tenant_id <> %2$L) FROM hits$q$, p.term, p.tenant_id) INTO n, nf;
    INSERT INTO kspike.rls_result VALUES ('R5', p.rk, p.term, p.kind, 'split_bm25 (RLS only)', n, nf, least(p.own_full, 100), nf = 0 AND n = least(p.own_full, 100));
  END LOOP;
END $$;

-- R6: the empty setting
DO $$
DECLARE n bigint; nt bigint;
BEGIN
  PERFORM set_config('app.current_tenant_id', '', true);
  SELECT count(*), count(DISTINCT tenant_id) INTO n, nt FROM kspike.si_full;
  INSERT INTO kspike.rls_result VALUES ('R6', NULL, NULL, NULL, 'empty setting: rows / tenants', n, nt, NULL, NULL);
END $$;

SELECT check_id, variant, count(*) AS probes, count(*) FILTER (WHERE ok) AS pass,
       count(*) FILTER (WHERE NOT ok) AS fail, sum(rows_seen) AS rows_seen, sum(foreign_rows) AS foreign_rows
FROM kspike.rls_result GROUP BY 1, 2 ORDER BY 1;
