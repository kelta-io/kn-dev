-- Production half, step 1. Run as superuser against `spike_k` (a FILE_COPY of the clone's
-- platform DB). Never against the platform DB itself. Builds schema `kspike`:
--   kspike.si_asis  copy of search_index as it stands (what prod serves today)
--   kspike.si_full  the index rebuilt from every record of every active user collection,
--                   with SearchIndexService.buildSearchContent / extractDisplayValue rules
-- Both get a `simple` and an `english` tsvector, GIN indexes, and prod's RLS policy pair.
\set ON_ERROR_STOP 1
DROP SCHEMA IF EXISTS kspike CASCADE;
CREATE SCHEMA kspike;

CREATE TABLE kspike.si_asis AS
SELECT tenant_id::text, collection_id::text, collection_name::text, record_id::text,
       display_value::text, coalesce(search_content, '') AS search_content
FROM public.search_index;

CREATE TABLE kspike.si_full (tenant_id text, collection_id text, collection_name text,
                             record_id text, display_value text, search_content text);

-- camelCase field name -> physical column (2,157 of 2,197 active fields resolve this way).
CREATE FUNCTION kspike.col(fname text) RETURNS text LANGUAGE sql IMMUTABLE AS
$$ SELECT lower(regexp_replace(fname, '([a-z0-9])([A-Z])', '\1_\2', 'g')) $$;

DO $$
DECLARE
  c record; disp text; srch text[]; fb text; content_expr text; display_expr text;
  fallbacks text[] := ARRAY['name', 'title', 'displayName', 'display_name', 'label', 'subject'];
  have_cols text[];
BEGIN
  FOR c IN SELECT col.id, col.name, col.tenant_id, t.slug, col.display_field_id
           FROM public.collection col JOIN public.tenant t ON t.id = col.tenant_id
           WHERE col.active AND NOT coalesce(col.system_collection, false)
             AND to_regclass(format('%I.%I', t.slug, col.name)) IS NOT NULL LOOP
    SELECT array_agg(column_name::text) INTO have_cols FROM information_schema.columns
     WHERE table_schema = c.slug AND table_name = c.name;
    -- display field, unless it carries a masking config
    SELECT f.name INTO disp FROM public.field f
     WHERE f.id = c.display_field_id AND f.active AND NOT coalesce(f.field_type_config ? 'masking', false)
       AND kspike.col(f.name) = ANY (have_cols);
    -- searchable fields, field order, minus display and masked
    SELECT array_agg(f.name ORDER BY f.field_order, f.name) INTO srch FROM public.field f
     WHERE f.collection_id = c.id AND f.active AND f.searchable
       AND NOT coalesce(f.field_type_config ? 'masking', false)
       AND f.name IS DISTINCT FROM disp AND kspike.col(f.name) = ANY (have_cols);
    -- fallback display field only when no display field is configured
    fb := NULL;
    IF c.display_field_id IS NULL THEN
      SELECT x INTO fb FROM unnest(fallbacks) WITH ORDINALITY u(x, o)
       WHERE kspike.col(x) = ANY (have_cols) AND x <> ALL (coalesce(srch, '{}'))
         AND EXISTS (SELECT 1 FROM public.field f WHERE f.collection_id = c.id AND f.active AND f.name = x
                     AND NOT coalesce(f.field_type_config ? 'masking', false))
       ORDER BY o LIMIT 1;
    END IF;
    content_expr := concat_ws(', ',
      CASE WHEN disp IS NOT NULL THEN format('nullif(trim(%I::text), %L)', kspike.col(disp), '') END,
      (SELECT string_agg(format('nullif(trim(%I::text), %L)', kspike.col(s), ''), ', ') FROM unnest(srch) s),
      CASE WHEN fb IS NOT NULL THEN format('nullif(trim(%I::text), %L)', kspike.col(fb), '') END);
    display_expr := CASE WHEN disp IS NOT NULL THEN format('%I::text', kspike.col(disp)) END;
    IF display_expr IS NULL THEN
      SELECT string_agg(format('%I::text', kspike.col(x)), ', ' ORDER BY o) INTO display_expr
      FROM unnest(fallbacks) WITH ORDINALITY u(x, o) WHERE kspike.col(x) = ANY (have_cols);
    END IF;
    EXECUTE format(
      'INSERT INTO kspike.si_full SELECT %L, %L, %L, id::text, left(coalesce(%s, id::text), 500), %s FROM %I.%I',
      c.tenant_id, c.id, c.name,
      coalesce(display_expr, 'NULL'),
      CASE WHEN content_expr = '' OR content_expr IS NULL THEN quote_literal('')
           ELSE format('concat_ws(%L, %s)', ' ', content_expr) END,
      c.slug, c.name);
  END LOOP;
END $$;

DO $$
DECLARE t text;
BEGIN
  FOREACH t IN ARRAY ARRAY['si_asis', 'si_full'] LOOP
    EXECUTE format('ALTER TABLE kspike.%I ADD COLUMN tsv_simple tsvector, ADD COLUMN tsv_english tsvector', t);
    EXECUTE format($u$UPDATE kspike.%I SET tsv_simple = to_tsvector('simple', search_content),
                                            tsv_english = to_tsvector('english', search_content)$u$, t);
    EXECUTE format('CREATE INDEX ON kspike.%I (tenant_id)', t);
    EXECUTE format('CREATE INDEX ON kspike.%I USING gin (tsv_simple)', t);
    EXECUTE format('CREATE INDEX ON kspike.%I USING gin (tsv_english)', t);
    -- prod's policy pair, verbatim from public.search_index
    EXECUTE format('ALTER TABLE kspike.%I ENABLE ROW LEVEL SECURITY', t);
    EXECUTE format('ALTER TABLE kspike.%I FORCE ROW LEVEL SECURITY', t);
    EXECUTE format($p$CREATE POLICY tenant_isolation ON kspike.%I USING (tenant_id = COALESCE((SELECT public.kelta_pinned_tenant()), current_setting('app.current_tenant_id', true)))$p$, t);
    EXECUTE format($p$CREATE POLICY admin_bypass ON kspike.%I USING (((SELECT public.kelta_pinned_tenant()) IS NULL) AND current_setting('app.current_tenant_id', true) = '')$p$, t);
    EXECUTE format('ANALYZE kspike.%I', t);
  END LOOP;
END $$;

SELECT 'si_asis' t, count(*), count(DISTINCT tenant_id) FROM kspike.si_asis
UNION ALL SELECT 'si_full', count(*), count(DISTINCT tenant_id) FROM kspike.si_full;
