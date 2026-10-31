-- Synthetic production-shaped data for the public schema.
-- Expects spike.target (loaded by gen-data.sh from prod-shape/spike-l-prod-tables.psv).
-- Every id is a canonical lower-case UUID string; FK columns pick existing parent ids; the
-- non-UUID values from prod-shape/README.md are seeded at the stated counts at the end.
\set ON_ERROR_STOP 1
SET client_min_messages = warning;

CREATE EXTENSION IF NOT EXISTS pgcrypto SCHEMA spike;

-- 2,048 incompressible 16 KB blocks (base64 of random bytes; pglz cannot shrink them, so the
-- on-disk size matches the prod on-disk size, which is post-compression).
DROP TABLE IF EXISTS spike.pool;
CREATE TABLE spike.pool (i int PRIMARY KEY, b text);
INSERT INTO spike.pool
SELECT i, (SELECT string_agg(encode(spike.gen_random_bytes(768), 'base64'), '')
           FROM generate_series(1, 16 + 0 * i))
FROM generate_series(0, 2047) i;

-- Hand overrides for columns a generic value cannot satisfy (regex CHECKs, ranges).
DROP TABLE IF EXISTS spike.override;
CREATE TABLE spike.override (rel text, col text, expr text, PRIMARY KEY (rel, col));
INSERT INTO spike.override VALUES
  ('tenant', 'slug', '''t'' || g || ''x'''),
  ('oidc_provider', 'issuer', '''https://idp'' || g || ''.example.test'''),
  ('migration_run', 'from_version', 'g'),
  ('migration_run', 'to_version', 'g + 1'),
  ('migration_step', 'step_number', 'g'),
  ('ui_menu_item', 'display_order', 'g'),
  ('telehealth_appointment', 'scheduled_end', 'now() - g * interval ''1 second'' + interval ''30 minutes'''),
  ('telehealth_availability', 'kind', '''EXCEPTION'''),
  ('telehealth_availability', 'exception_date', 'current_date + g::int');

DROP TABLE IF EXISTS spike.fill_log;
CREATE TABLE spike.fill_log (rel text, n bigint, pad int, ms numeric, err text);

CREATE OR REPLACE FUNCTION spike.fill(p_rel text, p_n bigint) RETURNS void
LANGUAGE plpgsql AS $fn$
DECLARE
  relid oid := format('public.%I', p_rel)::regclass;
  a record;
  cols text[] := '{}';
  exprs text[] := '{}';
  joins text := '';
  k int := 0;
  t record;
  heap_per_row numeric;
  pad int := 0;
  pad_cols text[] := '{}';
  per_pad int;
  lit text;
  cnt bigint;
  sql text;
  t0 timestamptz := clock_timestamp();
  uuid_re constant text := '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$';
  mult constant int[] := ARRAY[7919, 104729, 1299709, 15485863, 179424673, 2038074743, 49979687, 86028121, 32452843, 961748941];
BEGIN
  IF p_n <= 0 THEN RETURN; END IF;
  SELECT * INTO t FROM spike.target WHERE relname = p_rel;
  heap_per_row := CASE WHEN t.total_mb > 0
                       THEN (t.total_mb - t.idx_mb) * 1048576.0 / greatest(t.est_rows, 1) ELSE 0 END;
  IF heap_per_row > 400 THEN
    pad := (heap_per_row - 250)::int;
    -- payload columns: json/jsonb/text not in any index and not in a CHECK
    SELECT coalesce(array_agg(attname ORDER BY (atttypid = 'jsonb'::regtype) DESC, attnum), '{}') INTO pad_cols
    FROM pg_attribute pa
    WHERE attrelid = relid AND attnum > 0 AND NOT attisdropped
      AND atttypid IN ('jsonb'::regtype, 'json'::regtype, 'text'::regtype)
      AND NOT EXISTS (SELECT 1 FROM pg_index i WHERE i.indrelid = relid AND pa.attnum = ANY (i.indkey))
      AND NOT EXISTS (SELECT 1 FROM pg_constraint c WHERE c.conrelid = relid AND c.contype = 'c' AND pa.attnum = ANY (c.conkey));
    pad_cols := pad_cols[1:2];
  END IF;

  FOR a IN
    SELECT pa.attname, pa.attnum, pa.attnotnull, pa.atthasdef, pa.atttypid, format_type(pa.atttypid, pa.atttypmod) AS typ,
           pa.atttypmod,
           (SELECT c.confrelid FROM pg_constraint c WHERE c.conrelid = relid AND c.contype = 'f' AND c.conkey = ARRAY[pa.attnum] LIMIT 1) AS fk_rel,
           (SELECT fa.attname FROM pg_constraint c JOIN pg_attribute fa ON fa.attrelid = c.confrelid AND fa.attnum = c.confkey[1]
             WHERE c.conrelid = relid AND c.contype = 'f' AND c.conkey = ARRAY[pa.attnum] LIMIT 1) AS fk_col,
           (SELECT (regexp_match(pg_get_constraintdef(c.oid), '''([^'']*)''::'))[1] FROM pg_constraint c
             WHERE c.conrelid = relid AND c.contype = 'c' AND c.conkey = ARRAY[pa.attnum] LIMIT 1) AS chk_lit,
           (SELECT o.expr FROM spike.override o WHERE o.rel = p_rel AND o.col = pa.attname) AS ovr
    FROM pg_attribute pa
    WHERE pa.attrelid = relid AND pa.attnum > 0 AND NOT pa.attisdropped AND pa.attgenerated = ''
    ORDER BY pa.attnum
  LOOP
    IF a.ovr IS NOT NULL THEN
      cols := cols || quote_ident(a.attname); exprs := exprs || a.ovr; CONTINUE;
    END IF;
    -- FK column (or a tenant_id without FK): pick an existing parent id
    IF a.fk_rel IS NOT NULL OR (a.attname = 'tenant_id' AND a.atttypid = 'varchar'::regtype) THEN
      IF a.fk_rel = relid THEN
        CONTINUE;  -- self reference: NULL
      END IF;
      DECLARE prel text := coalesce(a.fk_rel::regclass::text, 'tenant'); pcol text := coalesce(a.fk_col, 'id');
      BEGIN
        EXECUTE format('SELECT count(*) FROM %s WHERE %I::text ~ %L', prel, pcol, uuid_re) INTO cnt;
        IF cnt = 0 THEN
          IF a.attnotnull THEN RAISE EXCEPTION 'parent % of %.% is empty', prel, p_rel, a.attname; END IF;
          CONTINUE;
        END IF;
        k := k + 1;
        joins := joins || format(
          ' JOIN (SELECT %I AS v, (row_number() OVER ()) - 1 AS rn FROM %s WHERE %I::text ~ %L) f%s ON f%s.rn = (g::bigint * %s) %% %s',
          pcol, prel, pcol, uuid_re, k, k, mult[1 + (k - 1) % 10], cnt);
        cols := cols || quote_ident(a.attname); exprs := exprs || format('f%s.v', k);
        CONTINUE;
      END;
    END IF;
    IF a.attname = ANY (pad_cols) THEN
      per_pad := pad / cardinality(pad_cols);
      cols := cols || quote_ident(a.attname);
      exprs := exprs || CASE WHEN a.atttypid IN ('jsonb'::regtype, 'json'::regtype)
          THEN format('jsonb_build_object(''d'', substr((SELECT b FROM spike.pool WHERE i = g %% 2048), 1 + g %% 97, %s))', per_pad)
          ELSE format('substr((SELECT b FROM spike.pool WHERE i = g %% 2048), 1 + g %% 97, %s)', per_pad) END;
      CONTINUE;
    END IF;
    IF a.typ = 'character varying(36)' THEN
      cols := cols || quote_ident(a.attname);
      exprs := exprs || CASE WHEN a.attnotnull OR a.attname IN ('id', 'created_by', 'updated_by') OR a.attname LIKE '%\_id'
                             THEN 'gen_random_uuid()::text' ELSE 'NULL' END;
      CONTINUE;
    END IF;
    IF a.atttypid = 'uuid'::regtype THEN
      IF NOT a.atthasdef THEN cols := cols || quote_ident(a.attname); exprs := exprs || 'gen_random_uuid()'; END IF;
      CONTINUE;
    END IF;
    IF a.atthasdef OR NOT a.attnotnull THEN CONTINUE; END IF;
    -- NOT NULL without default: a type-shaped value
    lit := CASE
      WHEN a.chk_lit IS NOT NULL THEN quote_literal(a.chk_lit)
      WHEN a.atttypid IN ('text'::regtype, 'varchar'::regtype, 'bpchar'::regtype) THEN
        CASE WHEN a.atttypmod > 4 THEN format('left(%L || g, %s)', left(a.attname, 3), a.atttypmod - 4)
             ELSE format('left(%L || g, %s)', 'v', greatest(a.atttypmod - 4, 1)) END
      WHEN a.atttypid IN ('int4'::regtype, 'int8'::regtype) THEN 'g'
      WHEN a.atttypid = 'int2'::regtype THEN '(g % 30000)::smallint'
      WHEN a.atttypid IN ('numeric'::regtype, 'float8'::regtype, 'float4'::regtype) THEN '1'
      WHEN a.atttypid = 'bool'::regtype THEN 'false'
      WHEN a.atttypid IN ('timestamptz'::regtype, 'timestamp'::regtype) THEN 'now() - g * interval ''1 second'''
      WHEN a.atttypid = 'date'::regtype THEN 'current_date'
      WHEN a.atttypid IN ('jsonb'::regtype, 'json'::regtype) THEN '''{}'''
      WHEN a.atttypid = 'bytea'::regtype THEN '''\x00''::bytea'
      WHEN a.atttypid = 'inet'::regtype THEN '''127.0.0.1'''
      WHEN a.atttypid = 'interval'::regtype THEN '''1 second'''
      WHEN a.typ LIKE '%[]' THEN '''{}'''
      ELSE NULL END;
    IF lit IS NULL THEN RAISE EXCEPTION 'no generic value for %.% (%)', p_rel, a.attname, a.typ; END IF;
    cols := cols || quote_ident(a.attname); exprs := exprs || lit;
  END LOOP;

  sql := format('INSERT INTO public.%I (%s) SELECT %s FROM generate_series(1, %s) g%s',
                p_rel, array_to_string(cols, ', '), array_to_string(exprs, ', '), p_n, joins);
  EXECUTE sql;
  INSERT INTO spike.fill_log VALUES (p_rel, p_n, pad, extract(epoch FROM clock_timestamp() - t0) * 1000, NULL);
EXCEPTION WHEN OTHERS THEN
  INSERT INTO spike.fill_log VALUES (p_rel, p_n, pad, extract(epoch FROM clock_timestamp() - t0) * 1000, SQLERRM || ' :: ' || left(sql, 400));
END $fn$;

-- Fill in FK order: a table goes once every NOT NULL FK parent is done (nullable FKs to
-- tables not yet done stay NULL). Prefer tables whose every parent is done.
CREATE OR REPLACE PROCEDURE spike.fill_all() LANGUAGE plpgsql AS $pr$
DECLARE
  done text[] := '{}';
  todo text[];
  pick text;
  have bigint;
  want bigint;
BEGIN
  SELECT array_agg(relname ORDER BY relname) INTO todo FROM spike.target t
  WHERE EXISTS (SELECT 1 FROM pg_tables WHERE schemaname = 'public' AND tablename = t.relname);
  WHILE cardinality(todo) > 0 LOOP
    SELECT r INTO pick FROM unnest(todo) r
    WHERE NOT EXISTS (
      SELECT 1 FROM pg_constraint c
      WHERE c.conrelid = format('public.%I', r)::regclass AND c.contype = 'f'
        AND c.confrelid <> c.conrelid AND NOT (c.confrelid::regclass::text = ANY (done)))
    ORDER BY r LIMIT 1;
    IF pick IS NULL THEN
      SELECT r INTO pick FROM unnest(todo) r
      WHERE NOT EXISTS (
        SELECT 1 FROM pg_constraint c JOIN pg_attribute a ON a.attrelid = c.conrelid AND a.attnum = c.conkey[1]
        WHERE c.conrelid = format('public.%I', r)::regclass AND c.contype = 'f' AND a.attnotnull
          AND c.confrelid <> c.conrelid AND NOT (c.confrelid::regclass::text = ANY (done)))
      ORDER BY r LIMIT 1;
    END IF;
    IF pick IS NULL THEN RAISE EXCEPTION 'FK cycle among %', todo; END IF;
    EXECUTE format('SELECT count(*) FROM public.%I', pick) INTO have;
    SELECT greatest(est_rows, 0) INTO want FROM spike.target WHERE relname = pick;
    PERFORM spike.fill(pick, want - have);
    COMMIT;
    done := done || pick;
    todo := array_remove(todo, pick);
  END LOOP;
END $pr$;

-- prod has one bulk_job row with a non-UUID creator although the estimate says 0
UPDATE spike.target SET est_rows = 1 WHERE relname = 'bulk_job';

CALL spike.fill_all();

-- ---------------------------------------------------------------------------------------
-- Non-UUID values at the prod counts (prod-shape/README.md, spike-l-nonuuid-public.txt).
-- The baseline already seeds: tenant 'system', platform_user 'system' (tenant 'system'),
-- 17 email_template rows with tenant 'system' (16 with created_by 'system'), user_group
-- '00000000-0000-0000-0000-00000000-000', oidc_provider 'local-keycloak' and 'kelta-api-provider'.
-- ---------------------------------------------------------------------------------------
-- email_template.created_by: 18 non-UUID in prod -> 2 more 'system'
UPDATE email_template SET created_by = 'system'
WHERE id IN (SELECT id FROM email_template WHERE tenant_id <> 'system' ORDER BY id LIMIT 2);
-- record_tombstone.tenant_id = 'default' (the system tenant's slug written where its id belongs): 355
UPDATE record_tombstone SET tenant_id = 'default'
WHERE id IN (SELECT id FROM record_tombstone ORDER BY id LIMIT 355);
-- actor columns holding a non-id string (17-32 chars, not slug-shaped); values are synthetic
UPDATE analytics_event SET member_id = 'anon.' || substr(md5(id::text), 1, 12) || '@example.test'
WHERE id IN (SELECT id FROM analytics_event ORDER BY id LIMIT 19);
UPDATE credential SET created_by = 'svc.' || substr(md5(id), 1, 14) || '@example.test',
                      updated_by = 'svc.' || substr(md5(id), 1, 14) || '@example.test'
WHERE id IN (SELECT id FROM credential ORDER BY id LIMIT 3);
UPDATE flow_version SET created_by = 'ops.' || substr(md5(id), 1, 14) || '@example.test'
WHERE id IN (SELECT id FROM flow_version ORDER BY id LIMIT 2);
UPDATE bulk_job SET created_by = 'cli.' || substr(md5(id), 1, 14) || '@example.test'
WHERE id IN (SELECT id FROM bulk_job ORDER BY id LIMIT 1);
-- user_group: 2 hand-seeded 36-character ids that are not hex
UPDATE user_group SET id = '00000000-0000-0000-0000-00000000-002'
WHERE id = (SELECT id FROM user_group WHERE id ~ '^[0-9a-f-]{36}$' AND id <> '00000000-0000-0000-0000-00000000-000' ORDER BY id LIMIT 1)
  AND NOT EXISTS (SELECT 1 FROM user_group WHERE id = '00000000-0000-0000-0000-00000000-002');
-- oidc_provider: 1 nine-character slug id, and the matching setup_audit_trail.entity_id
DELETE FROM oidc_provider WHERE id = 'local-keycloak';
UPDATE oidc_provider SET id = 'spike-sso' WHERE id = 'kelta-api-provider';
UPDATE setup_audit_trail SET entity_id = 'spike-sso'
WHERE id = (SELECT id FROM setup_audit_trail ORDER BY id LIMIT 1);
