-- Multi-tenant synthetic search index: 1,000,000 rows across 1,000 tenants (Zipf s=1 skew).
-- Runs as kn_app. Needs ir.docs (relevance-load) for a realistic word distribution.
-- Three copies of the same rows:
--   mt.si_none  no full-text index at all (write baseline)
--   mt.si_ts    today: search_vector tsvector kept by a BEFORE trigger + GIN (V88 shape)
--   mt.si_bm25  pg_search BM25 index, no tsvector column
\timing off
DROP SCHEMA IF EXISTS mt CASCADE;
CREATE SCHEMA mt;
SELECT setseed(0.42);

-- Word pool: each corpus word repeated in proportion to its frequency (about 1M entries),
-- so a uniform pick from the pool follows the real (Zipf-like) word distribution.
CREATE TABLE mt.pool_words (i int PRIMARY KEY, word text NOT NULL);
WITH w AS (
  SELECT word, nentry FROM ts_stat('SELECT tsv_simple FROM ir.docs')
  WHERE word ~ '^[a-z]{2,}$' AND nentry >= 2
), t AS (SELECT sum(nentry) AS total FROM w),
rep AS (SELECT word, greatest(1, round(nentry * 1000000.0 / total))::int AS n FROM w, t)
INSERT INTO mt.pool_words
SELECT row_number() OVER (), word FROM rep, generate_series(1, rep.n);
ANALYZE mt.pool_words;

CREATE TABLE mt.tenants (n int PRIMARY KEY, id varchar(36) NOT NULL UNIQUE, nrows int NOT NULL);
WITH w AS (SELECT n, 1.0 / n AS w FROM generate_series(1, 1000) n),
     s AS (SELECT sum(w) AS total FROM w)
INSERT INTO mt.tenants
SELECT n, md5('tenant-' || n)::uuid::text, greatest(1, round(1000000 * w / total))::int FROM w, s;

CREATE TABLE mt.base (
  k int PRIMARY KEY, tenant_n int NOT NULL, collection_name text NOT NULL, search_content text NOT NULL
);
DO $$
DECLARE pool int := (SELECT max(i) FROM mt.pool_words); lo int; total int;
BEGIN
  CREATE TEMP TABLE docs AS
  SELECT row_number() OVER (ORDER BY t.n, g)::int AS k, t.n AS tenant_n,
         (ARRAY['accounts','contacts','orders','tickets','notes','products','invoices','projects'])
           [1 + floor(random() * 8)::int] AS collection_name,
         5 + floor(random() * 56)::int AS nwords
  FROM mt.tenants t, generate_series(1, t.nrows) g;
  total := (SELECT max(k) FROM docs);
  lo := 1;
  WHILE lo <= total LOOP
    INSERT INTO mt.base
    SELECT d.k, d.tenant_n, d.collection_name, string_agg(p.word, ' ' ORDER BY x.pos)
    FROM (SELECT d.k, w.pos, 1 + floor(random() * pool)::int AS r
          FROM docs d, generate_series(1, d.nwords) w(pos) WHERE d.k BETWEEN lo AND lo + 99999) x
    JOIN docs d ON d.k = x.k
    JOIN mt.pool_words p ON p.i = x.r
    GROUP BY d.k, d.tenant_n, d.collection_name;
    lo := lo + 100000;
  END LOOP;
END $$;
ANALYZE mt.base;

-- The reference table shape (V88 + baseline), minus the FKs to tenant/collection.
CREATE FUNCTION mt.make_table(name text, with_vector boolean) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
  EXECUTE format($t$
    CREATE TABLE mt.%I (
      id varchar(36) PRIMARY KEY,
      tenant_id varchar(36) NOT NULL,
      collection_id varchar(36) NOT NULL,
      collection_name varchar(100) NOT NULL,
      record_id varchar(36) NOT NULL,
      display_value varchar(500),
      search_content text,
      %s
      created_at timestamptz NOT NULL DEFAULT now(),
      updated_at timestamptz NOT NULL DEFAULT now(),
      CONSTRAINT %I UNIQUE (tenant_id, collection_name, record_id))$t$,
    name, CASE WHEN with_vector THEN 'search_vector tsvector,' ELSE '' END, name || '_uk');
  EXECUTE format('CREATE INDEX ON mt.%I (tenant_id)', name);
  -- RLS exactly as the reference: ENABLE + FORCE, tenant_isolation + admin_bypass ('').
  EXECUTE format('ALTER TABLE mt.%I ENABLE ROW LEVEL SECURITY', name);
  EXECUTE format('ALTER TABLE ONLY mt.%I FORCE ROW LEVEL SECURITY', name);
  EXECUTE format($p$CREATE POLICY tenant_isolation ON mt.%I FOR ALL
    USING (((tenant_id)::text = current_setting('app.current_tenant_id'::text, true)))
    WITH CHECK (((tenant_id)::text = current_setting('app.current_tenant_id'::text, true)))$p$, name);
  EXECUTE format($p$CREATE POLICY admin_bypass ON mt.%I
    USING ((current_setting('app.current_tenant_id'::text, true) = ''::text))$p$, name);
END $$;
SELECT mt.make_table('si_none', false), mt.make_table('si_ts', true), mt.make_table('si_bm25', false);

-- Today's trigger (V88), verbatim apart from the schema.
CREATE FUNCTION mt.search_index_update_vector() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    NEW.search_vector := to_tsvector('simple', COALESCE(NEW.search_content, ''));
    NEW.updated_at := NOW();
    RETURN NEW;
END;
$$;
CREATE TRIGGER trig_search_index_vector BEFORE INSERT OR UPDATE OF search_content ON mt.si_ts
  FOR EACH ROW EXECUTE FUNCTION mt.search_index_update_vector();

-- Pool of 100k fresh documents for the write benchmark.
CREATE TABLE mt.content_pool (i int PRIMARY KEY, search_content text NOT NULL);
INSERT INTO mt.content_pool
SELECT row_number() OVER (), search_content FROM (SELECT search_content FROM mt.base ORDER BY random() LIMIT 100000) s;

-- Search benchmark query pool: 1- and 2-word queries from the same word distribution, minus
-- stopwords and words under 3 letters (the endpoint's minimum query length is 3).
CREATE TABLE mt.bench_queries (i int PRIMARY KEY, q text NOT NULL);
INSERT INTO mt.bench_queries
SELECT row_number() OVER (), q FROM (
  SELECT CASE WHEN r.g % 2 = 0 THEN a.word ELSE a.word || ' ' || b.word END AS q
  FROM (SELECT g, 1 + floor(random() * 1000000)::int AS ra, 1 + floor(random() * 1000000)::int AS rb
        FROM generate_series(1, 8000) g) r
  JOIN mt.pool_words a ON a.i = r.ra
  JOIN mt.pool_words b ON b.i = r.rb
  WHERE length(a.word) >= 3 AND to_tsvector('english', a.word) <> ''::tsvector
    AND length(b.word) >= 3 AND to_tsvector('english', b.word) <> ''::tsvector
  ORDER BY r.g LIMIT 2000) s;
SELECT count(*) AS bench_queries FROM mt.bench_queries;

SELECT count(*) AS rows, count(DISTINCT tenant_n) AS tenants,
       round(avg(array_length(regexp_split_to_array(search_content, ' '), 1)), 1) AS avg_words,
       round(avg(length(search_content))) AS avg_chars
FROM mt.base;
SELECT n, nrows FROM mt.tenants WHERE n IN (1, 2, 10, 30, 100, 500, 1000) ORDER BY n;
