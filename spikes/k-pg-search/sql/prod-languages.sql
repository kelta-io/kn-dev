-- Production half: which languages the indexed text is in (kspike.si_full, every record of
-- every active user collection). A row's language = the snowball stopword list with the most
-- hits among its words; no hits = "no stopwords" (names, ids, codes, short titles). Also
-- counts rows with non-Latin scripts and with Latin diacritics. Aggregates only.
\set ON_ERROR_STOP 1
DROP TABLE IF EXISTS kspike.vocab, kspike.row_lang;
-- Words for language detection: whitespace tokens with a digit (ids, uuids, numbers, keys)
-- are dropped first, then the rest is split on non-letters.
CREATE OR REPLACE FUNCTION kspike.prose_words(t text) RETURNS SETOF text LANGUAGE sql IMMUTABLE AS $$
  SELECT w FROM regexp_split_to_table(lower(coalesce(t, '')), '\s+') tok,
                regexp_split_to_table(tok, '[^[:alpha:]]+') w
  WHERE tok !~ '[0-9]' AND w <> ''
$$;
CREATE TABLE kspike.vocab AS
SELECT DISTINCT w FROM kspike.si_full, kspike.prose_words(search_content) w;
ALTER TABLE kspike.vocab ADD COLUMN stop text[];
UPDATE kspike.vocab v SET stop = (
  SELECT array_agg(l ORDER BY l) FROM unnest(ARRAY['english','dutch','german','french','spanish','italian',
      'portuguese','swedish','danish','norwegian','finnish','russian','turkish','indonesian','romanian','hungarian']) l
  WHERE ts_lexize((l || '_stem')::regdictionary, v.w) = '{}');
CREATE INDEX ON kspike.vocab (w);

CREATE TABLE kspike.row_lang AS
WITH words AS (
  SELECT f.tenant_id, f.collection_name, f.record_id, w
  FROM kspike.si_full f, kspike.prose_words(f.search_content) w),
hits AS (
  SELECT tenant_id, collection_name, record_id, l, count(*) n
  FROM words JOIN kspike.vocab v USING (w), unnest(v.stop) l GROUP BY 1, 2, 3, 4),
best AS (
  SELECT DISTINCT ON (tenant_id, collection_name, record_id) tenant_id, collection_name, record_id, l, n,
         count(*) OVER (PARTITION BY tenant_id, collection_name, record_id, n) AS ties,
         max(n) OVER (PARTITION BY tenant_id, collection_name, record_id) AS mx
  FROM hits ORDER BY tenant_id, collection_name, record_id, n DESC, (l = 'english') DESC, l)
SELECT f.tenant_id, f.collection_name, f.record_id, length(f.search_content) AS chars,
       CASE WHEN f.search_content = '' THEN 'empty'
            WHEN f.search_content ~* '^\s*[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\s*$' THEN 'uuid only'
            WHEN b.l IS NULL THEN 'no stopwords'
            WHEN b.l = 'english' THEN 'english'
            ELSE b.l END AS lang,
       f.search_content ~ '[^\x01-\x7F]' AS non_ascii,
       f.search_content ~ '[Ѐ-ӿͰ-Ͽ֐-׿؀-ۿऀ-ॿ぀-ヿ㐀-鿿가-힯]' AS non_latin_script,
       f.search_content ~ '[À-ÖØ-öø-ÿĀ-ž]' AS latin_diacritic
FROM kspike.si_full f LEFT JOIN best b USING (tenant_id, collection_name, record_id);

-- Overall
SELECT lang, count(*) rows, round(100.0 * count(*) / sum(count(*)) OVER (), 1) pct_rows,
       round(100.0 * sum(chars) / sum(sum(chars)) OVER (), 1) pct_chars
FROM kspike.row_lang GROUP BY 1 ORDER BY 2 DESC;
SELECT count(*) FILTER (WHERE non_ascii) non_ascii_rows, count(*) FILTER (WHERE non_latin_script) non_latin_rows,
       count(*) FILTER (WHERE latin_diacritic) diacritic_rows, count(*) rows FROM kspike.row_lang;
-- Per tenant (ranked by rows, no ids): share of rows with stopwords that are English
SELECT row_number() OVER (ORDER BY count(*) DESC) tenant_rank, count(*) rows,
       count(*) FILTER (WHERE lang NOT IN ('empty', 'no stopwords', 'uuid only')) with_stopwords,
       round(100.0 * count(*) FILTER (WHERE lang = 'english') / nullif(count(*) FILTER (WHERE lang NOT IN ('empty', 'no stopwords', 'uuid only')), 0), 1) english_pct_of_prose,
       count(*) FILTER (WHERE non_latin_script) non_latin
FROM kspike.row_lang GROUP BY tenant_id ORDER BY 2 DESC;
