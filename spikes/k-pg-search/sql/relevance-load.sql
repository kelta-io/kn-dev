-- Relevance corpus: BEIR SciFact + NFCorpus test split. Runs as kn_app.
-- search content = title + ' ' + text, the way SearchIndexService.buildSearchContent joins the
-- display field and the searchable fields.
DROP SCHEMA IF EXISTS ir CASCADE;
CREATE SCHEMA ir;
CREATE TABLE ir.raw (ds text NOT NULL DEFAULT '', kind text NOT NULL DEFAULT '', line text NOT NULL);

CREATE TABLE ir.docs (
  ds text NOT NULL, id text NOT NULL, content text NOT NULL,
  tsv_simple tsvector, tsv_english tsvector,
  PRIMARY KEY (ds, id)
);
CREATE TABLE ir.queries (ds text NOT NULL, qid text NOT NULL, q text NOT NULL, PRIMARY KEY (ds, qid));
CREATE TABLE ir.qrels (ds text NOT NULL, qid text NOT NULL, docid text NOT NULL, rel int NOT NULL,
                       PRIMARY KEY (ds, qid, docid));
CREATE TABLE ir.run (
  ds text NOT NULL, variant text NOT NULL, qset text NOT NULL, qid text NOT NULL,
  rank int NOT NULL, docid text NOT NULL, score float8,
  PRIMARY KEY (ds, variant, qset, qid, rank)
);
CREATE TABLE ir.timing (ds text, variant text, qset text, n_queries int, total_ms float8, errors int);
