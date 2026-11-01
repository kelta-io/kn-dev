-- Production half, step 2b. Two tsvector fixes for what the first replay exposed on real,
-- identifier-heavy queries. Run after prod-variants.sql.
--  1. Split before parsing: Postgres' default parser keeps `a/b`, `x.sh`, `host.tld` and
--     `/path` as single file/host/url tokens, so `ReportViewPage/FieldEditor` never matches
--     `FieldEditor`. tsv_split indexes the text with every non-alphanumeric run as a space.
--  2. Term rarity: ts_rank has no IDF, so in an OR query a common term (`plt`) counts as much
--     as a rare one (`278`). The *_idf variant scores by the sum of matched terms' IDF
--     (doc frequency counted in the tenant at query time); the *_bm25 variant computes Okapi
--     BM25 (k1 1.2, b 0.75) from the tsvector itself. Both are plain SQL, no extension.
\set ON_ERROR_STOP 1
CREATE OR REPLACE FUNCTION kspike.split(t text) RETURNS text LANGUAGE sql IMMUTABLE AS
$$ SELECT regexp_replace(coalesce(t, ''), '[^[:alnum:]]+', ' ', 'g') $$;
DO $$
DECLARE t text;
BEGIN
  FOREACH t IN ARRAY ARRAY['si_asis', 'si_full'] LOOP
    EXECUTE format('ALTER TABLE kspike.%I ADD COLUMN IF NOT EXISTS tsv_split tsvector', t);
    EXECUTE format($u$UPDATE kspike.%I SET tsv_split = to_tsvector('english', kspike.split(search_content))$u$, t);
    EXECUTE format('CREATE INDEX IF NOT EXISTS %I ON kspike.%I USING gin (tsv_split)', t || '_tsv_split_idx', t);
    EXECUTE format('ANALYZE kspike.%I', t);
  END LOOP;
END $$;

-- Query lexemes of an english OR query over the split text.
CREATE OR REPLACE FUNCTION kspike.split_q(q text, pfx text DEFAULT 'none') RETURNS tsquery
LANGUAGE sql IMMUTABLE AS $$ SELECT kspike.en_or(kspike.split(q), pfx) $$;
CREATE OR REPLACE FUNCTION kspike.lexemes(tq tsquery) RETURNS SETOF text LANGUAGE sql IMMUTABLE AS
$$ SELECT DISTINCT replace(m[1], '''''', '''') FROM regexp_matches(tq::text, '''((?:[^'']|'''')+)''', 'g') m $$;

DELETE FROM kspike.variants WHERE variant IN ('split_or', 'split_or_lastpfx', 'split_idf', 'split_bm25');
DELETE FROM kspike.hits WHERE variant IN ('split_or', 'split_or_lastpfx', 'split_idf', 'split_bm25');
DELETE FROM kspike.timing WHERE variant IN ('split_or', 'split_or_lastpfx', 'split_idf', 'split_bm25');
INSERT INTO kspike.variants VALUES
('split_or', 'english over split text, OR, ts_rank(v,q,1)',
 $q$SELECT collection_name, record_id, ts_rank(tsv_split, kspike.split_q(%1$L), 1)::float8 AS score
    FROM kspike.%3$I WHERE tenant_id = %2$L AND tsv_split @@ kspike.split_q(%1$L)
    ORDER BY score DESC, collection_name, record_id LIMIT 100$q$),
('split_or_lastpfx', 'english over split text, OR, last term a prefix, ts_rank(v,q,1)',
 $q$SELECT collection_name, record_id, ts_rank(tsv_split, kspike.split_q(%1$L, 'last'), 1)::float8 AS score
    FROM kspike.%3$I WHERE tenant_id = %2$L AND tsv_split @@ kspike.split_q(%1$L, 'last')
    ORDER BY score DESC, collection_name, record_id LIMIT 100$q$),
('split_idf', 'english over split text, OR, score = sum of matched terms'' IDF, ts_rank tie-break',
 $q$WITH n AS MATERIALIZED (SELECT count(*)::float8 AS n FROM kspike.%3$I WHERE tenant_id = %2$L),
         w AS MATERIALIZED (SELECT l.lex, ln(1 + (n.n - d.df + 0.5) / (d.df + 0.5)) AS idf
               FROM kspike.lexemes(kspike.split_q(%1$L)) l(lex) CROSS JOIN n
               CROSS JOIN LATERAL (SELECT count(*)::float8 AS df FROM kspike.%3$I
                                   WHERE tenant_id = %2$L AND tsv_split @@ quote_literal(l.lex)::tsquery) d
               WHERE d.df > 0)
    SELECT collection_name, record_id,
           (SELECT sum(w.idf) FROM w WHERE s.tsv_split @@ quote_literal(w.lex)::tsquery)
             + 0.001 * ts_rank(tsv_split, kspike.split_q(%1$L), 1) AS score
    FROM kspike.%3$I s WHERE tenant_id = %2$L AND tsv_split @@ kspike.split_q(%1$L)
    ORDER BY score DESC, collection_name, record_id LIMIT 100$q$),
('split_bm25', 'english over split text, OR, Okapi BM25 from the tsvector (k1 1.2, b 0.75)',
 $q$WITH n AS MATERIALIZED (SELECT count(*)::float8 AS n, avg(length(tsv_split))::float8 AS avgdl
               FROM kspike.%3$I WHERE tenant_id = %2$L),
         w AS MATERIALIZED (SELECT l.lex, ln(1 + (n.n - d.df + 0.5) / (d.df + 0.5)) AS idf
               FROM kspike.lexemes(kspike.split_q(%1$L)) l(lex) CROSS JOIN n
               CROSS JOIN LATERAL (SELECT count(*)::float8 AS df FROM kspike.%3$I
                                   WHERE tenant_id = %2$L AND tsv_split @@ quote_literal(l.lex)::tsquery) d
               WHERE d.df > 0)
    SELECT collection_name, record_id,
           (SELECT sum(w.idf * u.tf * 2.2 / (u.tf + 1.2 * (0.25 + 0.75 * length(s.tsv_split) / greatest(n.avgdl, 1))))
            FROM w JOIN LATERAL (SELECT coalesce(array_length(x.positions, 1), 1)::float8 AS tf
                                 FROM unnest(s.tsv_split) x WHERE x.lexeme = w.lex) u ON true, n) AS score
    FROM kspike.%3$I s WHERE tenant_id = %2$L AND tsv_split @@ kspike.split_q(%1$L)
    ORDER BY score DESC, collection_name, record_id LIMIT 100$q$);

SELECT kspike.run(v.variant, t.tbl)
FROM kspike.variants v, (VALUES ('si_asis'), ('si_full')) t(tbl)
WHERE v.variant IN ('split_or', 'split_or_lastpfx', 'split_idf', 'split_bm25') ORDER BY v.variant, t.tbl;

SELECT t.tbl, t.variant, count(*) AS queries,
       count(*) FILTER (WHERE NOT EXISTS (SELECT 1 FROM kspike.hits h WHERE h.variant = t.variant AND h.tbl = t.tbl AND h.qid = t.qid)) AS zero_q,
       count(*) FILTER (WHERE t.err) AS errors
FROM kspike.timing t JOIN kspike.queries q USING (qid)
WHERE NOT q.probe AND t.variant LIKE 'split%' GROUP BY 1, 2 ORDER BY 1, 2;
