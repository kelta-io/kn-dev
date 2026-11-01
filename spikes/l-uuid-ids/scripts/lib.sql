-- Conversion library: plan, scan, strategy A (in place) and strategy B (copy and swap).
-- Lives in schema `spike` of the template; every run database is a FILE_COPY clone of it.
\set ON_ERROR_STOP 1
SET client_min_messages = warning;
CREATE SCHEMA IF NOT EXISTS spike;

CREATE TABLE IF NOT EXISTS spike.step_log (
  run text, strategy text, phase text, step text, rel text,
  started timestamptz, ms numeric, wal_bytes numeric);

-- ----------------------------------------------------------------------------------------
-- Scan: per varchar(36) column, non-null values and values that are not canonical UUIDs.
-- One pass per table (all its columns in one SELECT).
-- ----------------------------------------------------------------------------------------
CREATE OR REPLACE FUNCTION spike.scan_nonuuid(p_schema_like text)
RETURNS TABLE (rel text, col text, nonnull bigint, not_uuid bigint) LANGUAGE plpgsql AS $fn$
DECLARE
  r record; sel text; res bigint[]; cols text[]; i int;
  re constant text := '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$';
BEGIN
  FOR r IN
    SELECT c.oid, n.nspname, c.relname,
           array_agg(a.attname ORDER BY a.attnum) AS acols
    FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
    JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped
    WHERE c.relkind = 'r' AND n.nspname LIKE p_schema_like
      AND format_type(a.atttypid, a.atttypmod) = 'character varying(36)'
    GROUP BY c.oid, n.nspname, c.relname
  LOOP
    cols := r.acols;
    SELECT string_agg(format('count(%1$I), count(*) FILTER (WHERE %1$I !~ %2$L)', x, re), ', ')
      INTO sel FROM unnest(cols) x;
    EXECUTE format('SELECT ARRAY[%s]::bigint[] FROM %I.%I', sel, r.nspname, r.relname) INTO res;
    FOR i IN 1..cardinality(cols) LOOP
      rel := CASE WHEN r.nspname = 'public' THEN r.relname ELSE r.nspname || '.' || r.relname END;
      col := cols[i]; nonnull := res[2 * i - 1]; not_uuid := res[2 * i];
      RETURN NEXT;
    END LOOP;
  END LOOP;
END $fn$;

-- ----------------------------------------------------------------------------------------
-- Special handling.
--   id_map: every non-UUID string that is an id gets one fixed UUID, applied to every
--           converted column (FK or not), so references stay consistent.
--   actor columns: free-text actors (emails, client ids) -> NULL in the uuid column; the
--           original string is kept in public.kn_legacy_id_value.
-- ----------------------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS spike.id_map (old text PRIMARY KEY, new uuid NOT NULL, why text);
INSERT INTO spike.id_map VALUES
  ('system',  '00000000-0000-0000-0000-000000000000', 'sentinel tenant/user; nil UUID so TenantId::parse refuses it (C19)'),
  ('default', '00000000-0000-0000-0000-000000000001', 'slug of the system tenant written where its id belongs')
ON CONFLICT DO NOTHING;
CREATE TABLE IF NOT EXISTS spike.actor_col (rel text, col text, PRIMARY KEY (rel, col));
INSERT INTO spike.actor_col VALUES
  ('analytics_event', 'member_id'), ('credential', 'created_by'), ('credential', 'updated_by'),
  ('flow_version', 'created_by'), ('bulk_job', 'created_by')
ON CONFLICT DO NOTHING;

-- Hand-seeded non-UUID ids (user_group, oidc_provider): re-keyed to md5(old)::uuid, which is
-- deterministic, so a re-run (or a second environment) gets the same new id.
CREATE OR REPLACE FUNCTION spike.rekey(p_old text) RETURNS uuid LANGUAGE sql IMMUTABLE AS
$$ SELECT md5('kn-rekey:' || p_old)::uuid $$;

CREATE OR REPLACE FUNCTION spike.log(p_run text, p_strategy text, p_phase text, p_step text, p_rel text,
                                     p_t0 timestamptz, p_lsn0 pg_lsn) RETURNS void LANGUAGE sql AS $$
  INSERT INTO spike.step_log VALUES (p_run, p_strategy, p_phase, p_step, p_rel, p_t0,
    round(extract(epoch FROM clock_timestamp() - p_t0) * 1000, 1), pg_current_wal_lsn() - p_lsn0)
$$;

-- ----------------------------------------------------------------------------------------
-- Plan: the columns to convert = every varchar(36) column in scope, closed over FKs (a
-- varchar(255) actor column with an FK to platform_user.id must convert too).
-- ----------------------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS spike.conv_col (nsp text, rel text, col text, attnum int, rule text,
                                           PRIMARY KEY (nsp, rel, col));
CREATE OR REPLACE FUNCTION spike.plan(p_schema_like text) RETURNS int LANGUAGE plpgsql AS $fn$
DECLARE added int; total int;
  re constant text := '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$';
  r record; bad bigint;
BEGIN
  DELETE FROM spike.conv_col WHERE nsp LIKE p_schema_like;
  INSERT INTO spike.conv_col
  SELECT n.nspname, c.relname, a.attname, a.attnum, 'cast'
  FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
  JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped
  WHERE c.relkind = 'r' AND n.nspname LIKE p_schema_like
    AND format_type(a.atttypid, a.atttypmod) = 'character varying(36)';
  -- kelta-ai keeps tenant_id as varchar(255); its policies use the same expression, so it converts too
  INSERT INTO spike.conv_col
  SELECT n.nspname, c.relname, a.attname, a.attnum, 'cast-tenant-id'
  FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
  JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped
  WHERE c.relkind = 'r' AND n.nspname LIKE p_schema_like AND a.attname = 'tenant_id'
    AND a.atttypid = 'varchar'::regtype
  ON CONFLICT DO NOTHING;
  LOOP
    INSERT INTO spike.conv_col
    SELECT DISTINCT n.nspname, c.relname, a.attname, a.attnum, 'cast-fk-closure'
    FROM pg_constraint k
    JOIN pg_class c ON c.oid IN (k.conrelid, k.confrelid)
    JOIN pg_namespace n ON n.oid = c.relnamespace
    JOIN pg_attribute a ON a.attrelid = c.oid
      AND a.attnum = CASE WHEN c.oid = k.conrelid THEN k.conkey[1] ELSE k.confkey[1] END
    WHERE k.contype = 'f' AND n.nspname LIKE p_schema_like
      AND a.atttypid <> 'uuid'::regtype
      AND EXISTS (SELECT 1 FROM spike.conv_col x
                  JOIN pg_class xc ON xc.relname = x.rel JOIN pg_namespace xn ON xn.oid = xc.relnamespace AND xn.nspname = x.nsp
                  WHERE (xc.oid = k.conrelid AND x.attnum = k.conkey[1]) OR (xc.oid = k.confrelid AND x.attnum = k.confkey[1]))
    ON CONFLICT DO NOTHING;
    GET DIAGNOSTICS added = ROW_COUNT;
    EXIT WHEN added = 0;
  END LOOP;
  UPDATE spike.conv_col x SET rule = CASE WHEN at.attnotnull THEN 'actor-nn' ELSE 'actor' END
  FROM spike.actor_col a, pg_attribute at
  WHERE x.nsp = 'public' AND x.rel = a.rel AND x.col = a.col
    AND at.attrelid = format('public.%I', x.rel)::regclass AND at.attname = x.col;
  -- every other column: does it hold a non-UUID? then it must be fully covered by the map
  FOR r IN SELECT * FROM spike.conv_col WHERE nsp LIKE p_schema_like AND rule NOT LIKE 'actor%' LOOP
    EXECUTE format('SELECT count(*) FROM %I.%I WHERE %I::text !~ %L', r.nsp, r.rel, r.col, re) INTO bad;
    IF bad > 0 THEN
      UPDATE spike.conv_col SET rule = 'map' WHERE nsp = r.nsp AND rel = r.rel AND col = r.col;
      EXECUTE format(
        'INSERT INTO spike.id_map SELECT DISTINCT %1$I::text, spike.rekey(%1$I::text), %2$L FROM %3$I.%4$I '
        'WHERE %1$I::text !~ %5$L AND %1$I::text NOT IN (SELECT old FROM spike.id_map) '
        '  AND %2$L IN (''user_group.id'', ''oidc_provider.id'') ON CONFLICT DO NOTHING',
        r.col, r.rel || '.' || r.col, r.nsp, r.rel, re);
    END IF;
  END LOOP;
  SELECT count(*) INTO total FROM spike.conv_col WHERE nsp LIKE p_schema_like;
  RETURN total;
END $fn$;

-- ALTER ... USING may not contain a subquery, so the map lookup is a function.
CREATE OR REPLACE FUNCTION spike.map_id(p_old text) RETURNS uuid LANGUAGE sql STABLE AS
$$ SELECT new FROM spike.id_map WHERE old = p_old $$;

CREATE OR REPLACE FUNCTION spike.using_expr(p_col text, p_rule text) RETURNS text LANGUAGE sql IMMUTABLE AS $$
  SELECT CASE p_rule
    WHEN 'map' THEN format('CASE WHEN %1$I::text ~ ''^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'' THEN %1$I::uuid '
                           'ELSE coalesce(spike.map_id(%1$I::text), %1$I::uuid) END', p_col)
    WHEN 'actor' THEN format('CASE WHEN %1$I::text ~ ''^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'' THEN %1$I::uuid END', p_col)
    -- NOT NULL actor column: an unresolvable actor becomes the nil UUID (the 'system' user)
    WHEN 'actor-nn' THEN format('CASE WHEN %1$I::text ~ ''^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'' THEN %1$I::uuid '
                                'ELSE ''00000000-0000-0000-0000-000000000000''::uuid END', p_col)
    ELSE format('%I::uuid', p_col) END
$$;

-- default rewrite: (gen_random_uuid())::text -> gen_random_uuid(); anything else -> (expr)::uuid
CREATE OR REPLACE FUNCTION spike.new_default(p_def text) RETURNS text LANGUAGE sql IMMUTABLE AS $$
  SELECT CASE WHEN p_def IS NULL THEN NULL
              WHEN p_def = '(gen_random_uuid())::text' THEN 'gen_random_uuid()'
              ELSE '(' || p_def || ')::uuid' END
$$;

-- policy rewrite to keep uuid indexes usable (see RESULT.md §6)
CREATE OR REPLACE FUNCTION spike.rewrite_policy_expr(e text) RETURNS text LANGUAGE plpgsql IMMUTABLE AS $fn$
BEGIN
  IF e IS NULL THEN RETURN NULL; END IF;
  e := replace(e,
    'COALESCE(( SELECT kelta_pinned_tenant() AS kelta_pinned_tenant), current_setting(''app.current_tenant_id''::text, true))',
    '(COALESCE(( SELECT kelta_pinned_tenant() AS kelta_pinned_tenant), NULLIF(current_setting(''app.current_tenant_id''::text, true), ''''::text)))::uuid');
  e := replace(e, '= current_setting(''app.current_tenant_id''::text, true))',
                  '= (NULLIF(current_setting(''app.current_tenant_id''::text, true), ''''::text))::uuid)');
  e := replace(e, '(tenant_id)::text = ''system''::text', 'tenant_id = ''00000000-0000-0000-0000-000000000000''::uuid');
  e := regexp_replace(e, '\((([a-z_]+)\.)?([a-z_]+)\)::text', '\1\3', 'g');
  RETURN e;
END $fn$;

CREATE TABLE IF NOT EXISTS spike.saved_policy (nsp text, rel text, name text, permissive text, roles text, cmd text, qual text, with_check text);
CREATE TABLE IF NOT EXISTS spike.saved_fk (nsp text, rel text, name text, def text);
-- FKs that point INTO a phase's scope from outside it (production: tenant-schema reference
-- fields to public.platform_user.id; the synthetic shape has none). The phase that converts
-- the referenced side drops them; the phase that converts the referencing side re-adds them.
CREATE TABLE IF NOT EXISTS spike.saved_xfk (nsp text, rel text, name text, def text);
CREATE OR REPLACE VIEW spike.fk_to_restore AS
  SELECT nsp, rel, name, def FROM spike.saved_fk UNION ALL SELECT nsp, rel, name, def FROM spike.saved_xfk;

CREATE OR REPLACE FUNCTION spike.policy_sql(p spike.saved_policy, p_mode text) RETURNS text LANGUAGE sql AS $$
  SELECT format('CREATE POLICY %I ON %I.%I AS %s FOR %s TO %s%s%s', p.name, p.nsp, p.rel, p.permissive, p.cmd, p.roles,
    CASE WHEN p.qual IS NULL THEN '' ELSE ' USING (' || CASE WHEN p_mode = 'rewrite' THEN spike.rewrite_policy_expr(p.qual) ELSE p.qual END || ')' END,
    CASE WHEN p.with_check IS NULL THEN '' ELSE ' WITH CHECK (' || CASE WHEN p_mode = 'rewrite' THEN spike.rewrite_policy_expr(p.with_check) ELSE p.with_check END || ')' END)
$$;

-- shared prologue for A and B: legacy actor values, save + drop policies and FKs in scope
CREATE OR REPLACE PROCEDURE spike.prologue(p_run text, p_strategy text, p_phase text, p_like text)
LANGUAGE plpgsql AS $pr$
DECLARE t0 timestamptz; l0 pg_lsn; r record; n int;
BEGIN
  t0 := clock_timestamp(); l0 := pg_current_wal_lsn();
  n := spike.plan(p_like);
  PERFORM spike.log(p_run, p_strategy, p_phase, 'plan+preflight scan (' || n || ' cols)', NULL, t0, l0);
  COMMIT;

  t0 := clock_timestamp(); l0 := pg_current_wal_lsn();
  CREATE TABLE IF NOT EXISTS public.kn_legacy_id_value (
    table_name text NOT NULL, column_name text NOT NULL, row_id text NOT NULL, old_value text NOT NULL,
    PRIMARY KEY (table_name, column_name, row_id));
  FOR r IN SELECT * FROM spike.conv_col WHERE nsp LIKE p_like AND rule LIKE 'actor%' LOOP
    EXECUTE format('INSERT INTO public.kn_legacy_id_value SELECT %L, %L, id::text, %I FROM %I.%I '
                   'WHERE %I !~ ''^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'' ON CONFLICT DO NOTHING',
                   r.rel, r.col, r.col, r.nsp, r.rel, r.col);
  END LOOP;
  PERFORM spike.log(p_run, p_strategy, p_phase, 'save legacy actor values', NULL, t0, l0);
  COMMIT;

  t0 := clock_timestamp(); l0 := pg_current_wal_lsn();
  DELETE FROM spike.saved_policy WHERE nsp LIKE p_like;
  INSERT INTO spike.saved_policy
  SELECT schemaname, tablename, policyname, permissive,
         (SELECT string_agg(quote_ident(x), ', ') FROM unnest(roles) x), cmd, qual, with_check
  FROM pg_policies WHERE schemaname LIKE p_like;
  FOR r IN SELECT * FROM spike.saved_policy WHERE nsp LIKE p_like LOOP
    EXECUTE format('DROP POLICY %I ON %I.%I', r.name, r.nsp, r.rel);
  END LOOP;
  PERFORM spike.log(p_run, p_strategy, p_phase, 'drop policies', NULL, t0, l0);
  COMMIT;

  t0 := clock_timestamp(); l0 := pg_current_wal_lsn();
  DELETE FROM spike.saved_fk WHERE nsp LIKE p_like;
  INSERT INTO spike.saved_fk
  SELECT n.nspname, c.relname, k.conname, pg_get_constraintdef(k.oid)
  FROM pg_constraint k JOIN pg_class c ON c.oid = k.conrelid JOIN pg_namespace n ON n.oid = c.relnamespace
  WHERE k.contype = 'f' AND n.nspname LIKE p_like
    AND EXISTS (SELECT 1 FROM spike.conv_col x WHERE x.nsp = n.nspname
                AND (x.rel = c.relname OR x.rel = (SELECT relname FROM pg_class WHERE oid = k.confrelid)));
  FOR r IN SELECT * FROM spike.saved_fk WHERE nsp LIKE p_like LOOP
    EXECUTE format('ALTER TABLE %I.%I DROP CONSTRAINT %I', r.nsp, r.rel, r.name);
  END LOOP;
  INSERT INTO spike.saved_xfk
  SELECT n.nspname, c.relname, k.conname, pg_get_constraintdef(k.oid)
  FROM pg_constraint k JOIN pg_class c ON c.oid = k.conrelid JOIN pg_namespace n ON n.oid = c.relnamespace
  JOIN pg_class fc ON fc.oid = k.confrelid JOIN pg_namespace fn ON fn.oid = fc.relnamespace
  WHERE k.contype = 'f' AND n.nspname NOT LIKE p_like AND fn.nspname LIKE p_like
    AND EXISTS (SELECT 1 FROM spike.conv_col x WHERE x.nsp = fn.nspname AND x.rel = fc.relname);
  FOR r IN SELECT * FROM spike.saved_xfk WHERE nsp NOT LIKE p_like LOOP
    EXECUTE format('ALTER TABLE %I.%I DROP CONSTRAINT IF EXISTS %I', r.nsp, r.rel, r.name);
  END LOOP;
  PERFORM spike.log(p_run, p_strategy, p_phase, 'drop FKs', NULL, t0, l0);
  COMMIT;
END $pr$;

-- shared epilogue: FKs back (NOT VALID + VALIDATE, or plain), policies back, ANALYZE
CREATE OR REPLACE PROCEDURE spike.epilogue(p_run text, p_strategy text, p_phase text, p_like text,
                                           p_fk_mode text, p_policy_mode text)
LANGUAGE plpgsql AS $pr$
DECLARE t0 timestamptz; l0 pg_lsn; r record; sp spike.saved_policy; tall timestamptz; lall pg_lsn;
BEGIN
  IF p_fk_mode = 'notvalid' THEN
    t0 := clock_timestamp(); l0 := pg_current_wal_lsn();
    FOR r IN SELECT * FROM spike.fk_to_restore WHERE nsp LIKE p_like LOOP
      EXECUTE format('ALTER TABLE %I.%I ADD CONSTRAINT %I %s NOT VALID', r.nsp, r.rel, r.name, r.def);
    END LOOP;
    PERFORM spike.log(p_run, p_strategy, p_phase, 'add FKs NOT VALID', NULL, t0, l0);
    COMMIT;
    tall := clock_timestamp(); lall := pg_current_wal_lsn();
    FOR r IN SELECT * FROM spike.fk_to_restore WHERE nsp LIKE p_like LOOP
      t0 := clock_timestamp(); l0 := pg_current_wal_lsn();
      EXECUTE format('ALTER TABLE %I.%I VALIDATE CONSTRAINT %I', r.nsp, r.rel, r.name);
      PERFORM spike.log(p_run, p_strategy, p_phase, 'validate FK', r.nsp || '.' || r.rel || '.' || r.name, t0, l0);
      COMMIT;
    END LOOP;
    PERFORM spike.log(p_run, p_strategy, p_phase, 'validate FKs (all)', NULL, tall, lall);
    COMMIT;
  ELSE
    tall := clock_timestamp(); lall := pg_current_wal_lsn();
    FOR r IN SELECT * FROM spike.fk_to_restore WHERE nsp LIKE p_like LOOP
      t0 := clock_timestamp(); l0 := pg_current_wal_lsn();
      EXECUTE format('ALTER TABLE %I.%I ADD CONSTRAINT %I %s', r.nsp, r.rel, r.name, r.def);
      PERFORM spike.log(p_run, p_strategy, p_phase, 'add FK plain', r.nsp || '.' || r.rel || '.' || r.name, t0, l0);
      COMMIT;
    END LOOP;
    PERFORM spike.log(p_run, p_strategy, p_phase, 'add FKs plain (all)', NULL, tall, lall);
    COMMIT;
  END IF;
  DELETE FROM spike.saved_xfk WHERE nsp LIKE p_like;
  COMMIT;

  t0 := clock_timestamp(); l0 := pg_current_wal_lsn();
  FOR sp IN SELECT * FROM spike.saved_policy WHERE nsp LIKE p_like LOOP
    EXECUTE spike.policy_sql(sp, p_policy_mode);
  END LOOP;
  PERFORM spike.log(p_run, p_strategy, p_phase, 'create policies (' || p_policy_mode || ')', NULL, t0, l0);
  COMMIT;

  t0 := clock_timestamp(); l0 := pg_current_wal_lsn();
  FOR r IN SELECT DISTINCT nsp, rel FROM spike.conv_col WHERE nsp LIKE p_like LOOP
    EXECUTE format('ANALYZE %I.%I', r.nsp, r.rel);
  END LOOP;
  PERFORM spike.log(p_run, p_strategy, p_phase, 'analyze converted tables', NULL, t0, l0);
  COMMIT;
END $pr$;

-- ----------------------------------------------------------------------------------------
-- Strategy A: in place. One ALTER TABLE per table carrying every converted column, each in
-- its own transaction (so the ACCESS EXCLUSIVE lock lasts one table rewrite).
-- ----------------------------------------------------------------------------------------
CREATE OR REPLACE PROCEDURE spike.convert_a(p_run text, p_phase text, p_like text, p_fk_mode text, p_policy_mode text)
LANGUAGE plpgsql AS $pr$
DECLARE t0 timestamptz; l0 pg_lsn; r record; sub text; tall timestamptz; lall pg_lsn;
BEGIN
  CALL spike.prologue(p_run, 'A', p_phase, p_like);
  tall := clock_timestamp(); lall := pg_current_wal_lsn();
  FOR r IN
    SELECT x.nsp, x.rel,
           string_agg(
             CASE WHEN ad.adbin IS NOT NULL THEN format('ALTER COLUMN %I DROP DEFAULT, ', x.col) ELSE '' END
             || format('ALTER COLUMN %I TYPE uuid USING %s', x.col, spike.using_expr(x.col, x.rule))
             || CASE WHEN ad.adbin IS NOT NULL THEN format(', ALTER COLUMN %I SET DEFAULT %s', x.col,
                                                           spike.new_default(pg_get_expr(ad.adbin, ad.adrelid))) ELSE '' END,
             ', ' ORDER BY x.attnum) AS subs
    FROM spike.conv_col x
    JOIN pg_class c ON c.relname = x.rel JOIN pg_namespace n ON n.oid = c.relnamespace AND n.nspname = x.nsp
    LEFT JOIN pg_attrdef ad ON ad.adrelid = c.oid AND ad.adnum = x.attnum
    WHERE x.nsp LIKE p_like
    GROUP BY x.nsp, x.rel, c.oid
    ORDER BY pg_total_relation_size(c.oid) DESC
  LOOP
    t0 := clock_timestamp(); l0 := pg_current_wal_lsn();
    EXECUTE format('ALTER TABLE %I.%I %s', r.nsp, r.rel, r.subs);
    PERFORM spike.log(p_run, 'A', p_phase, 'alter table', r.nsp || '.' || r.rel, t0, l0);
    COMMIT;
  END LOOP;
  PERFORM spike.log(p_run, 'A', p_phase, 'alter tables (all)', NULL, tall, lall);
  COMMIT;
  CALL spike.epilogue(p_run, 'A', p_phase, p_like, p_fk_mode, p_policy_mode);
END $pr$;

-- ----------------------------------------------------------------------------------------
-- Strategy B: copy and swap. New table in a staging schema with uuid columns, INSERT ...
-- SELECT, build indexes, then per table: drop old, move new into place, restore RLS flags,
-- triggers and sequence ownership. FKs and policies as in A.
-- ----------------------------------------------------------------------------------------
CREATE OR REPLACE PROCEDURE spike.convert_b(p_run text, p_phase text, p_like text, p_fk_mode text, p_policy_mode text)
LANGUAGE plpgsql AS $pr$
DECLARE t0 timestamptz; l0 pg_lsn; r record; i record; stage text; sel text; def text; tall timestamptz; lall pg_lsn;
  rls boolean; frls boolean; trg record; seq record; seqs text[] := '{}'; k int;
BEGIN
  CALL spike.prologue(p_run, 'B', p_phase, p_like);
  -- copy + index build (no lock on the old table beyond ACCESS SHARE)
  tall := clock_timestamp(); lall := pg_current_wal_lsn();
  FOR r IN
    SELECT x.nsp, x.rel, c.oid
    FROM spike.conv_col x JOIN pg_class c ON c.relname = x.rel JOIN pg_namespace n ON n.oid = c.relnamespace AND n.nspname = x.nsp
    WHERE x.nsp LIKE p_like GROUP BY x.nsp, x.rel, c.oid ORDER BY pg_total_relation_size(c.oid) DESC
  LOOP
    stage := 'kn_stage_' || r.nsp;
    EXECUTE format('CREATE SCHEMA IF NOT EXISTS %I', stage);
    t0 := clock_timestamp(); l0 := pg_current_wal_lsn();
    EXECUTE format('CREATE TABLE %I.%I (LIKE %I.%I INCLUDING DEFAULTS INCLUDING CONSTRAINTS INCLUDING STORAGE '
                   'INCLUDING COMPRESSION INCLUDING GENERATED INCLUDING IDENTITY INCLUDING COMMENTS)', stage, r.rel, r.nsp, r.rel);
    IF obj_description(r.oid, 'pg_class') IS NOT NULL THEN
      EXECUTE format('COMMENT ON TABLE %I.%I IS %L', stage, r.rel, obj_description(r.oid, 'pg_class'));
    END IF;
    FOR i IN
      SELECT x.col, ad.adbin IS NOT NULL AS hasdef, pg_get_expr(ad.adbin, ad.adrelid) AS d
      FROM spike.conv_col x LEFT JOIN pg_attrdef ad ON ad.adrelid = r.oid AND ad.adnum = x.attnum
      WHERE x.nsp = r.nsp AND x.rel = r.rel
    LOOP
      EXECUTE format('ALTER TABLE %I.%I %s ALTER COLUMN %I TYPE uuid USING NULL%s', stage, r.rel,
                     CASE WHEN i.hasdef THEN format('ALTER COLUMN %I DROP DEFAULT,', i.col) ELSE '' END, i.col,
                     CASE WHEN i.hasdef THEN format(', ALTER COLUMN %I SET DEFAULT %s', i.col, spike.new_default(i.d)) ELSE '' END);
    END LOOP;
    SELECT string_agg(CASE WHEN x.col IS NOT NULL THEN spike.using_expr(a.attname, x.rule) ELSE quote_ident(a.attname) END, ', ' ORDER BY a.attnum)
      INTO sel
    FROM pg_attribute a LEFT JOIN spike.conv_col x ON x.nsp = r.nsp AND x.rel = r.rel AND x.col = a.attname
    WHERE a.attrelid = r.oid AND a.attnum > 0 AND NOT a.attisdropped AND a.attgenerated = '';
    EXECUTE format('INSERT INTO %I.%I OVERRIDING SYSTEM VALUE SELECT %s FROM %I.%I', stage, r.rel, sel, r.nsp, r.rel);
    PERFORM spike.log(p_run, 'B', p_phase, 'copy', r.nsp || '.' || r.rel, t0, l0);
    COMMIT;
    t0 := clock_timestamp(); l0 := pg_current_wal_lsn();
    FOR i IN
      SELECT ic.relname AS idx, pg_get_indexdef(ix.indexrelid) AS def, k.contype, k.conname
      FROM pg_index ix JOIN pg_class ic ON ic.oid = ix.indexrelid
      LEFT JOIN pg_constraint k ON k.conindid = ix.indexrelid AND k.contype IN ('p', 'u', 'x')
      WHERE ix.indrelid = r.oid
    LOOP
      def := replace(i.def, format(' ON %I.%I ', r.nsp, r.rel), format(' ON %I.%I ', stage, r.rel));
      EXECUTE def;
      IF i.contype = 'p' THEN
        EXECUTE format('ALTER TABLE %I.%I ADD CONSTRAINT %I PRIMARY KEY USING INDEX %I', stage, r.rel, i.conname, i.idx);
      ELSIF i.contype = 'u' THEN
        EXECUTE format('ALTER TABLE %I.%I ADD CONSTRAINT %I UNIQUE USING INDEX %I', stage, r.rel, i.conname, i.idx);
      END IF;
    END LOOP;
    PERFORM spike.log(p_run, 'B', p_phase, 'build indexes', r.nsp || '.' || r.rel, t0, l0);
    COMMIT;
  END LOOP;
  PERFORM spike.log(p_run, 'B', p_phase, 'copy + indexes (all)', NULL, tall, lall);
  COMMIT;

  -- swap, one transaction per table
  tall := clock_timestamp(); lall := pg_current_wal_lsn();
  FOR r IN
    SELECT x.nsp, x.rel, c.oid, c.relrowsecurity, c.relforcerowsecurity
    FROM spike.conv_col x JOIN pg_class c ON c.relname = x.rel JOIN pg_namespace n ON n.oid = c.relnamespace AND n.nspname = x.nsp
    WHERE x.nsp LIKE p_like GROUP BY x.nsp, x.rel, c.oid, c.relrowsecurity, c.relforcerowsecurity
  LOOP
    stage := 'kn_stage_' || r.nsp;
    t0 := clock_timestamp(); l0 := pg_current_wal_lsn();
    FOR seq IN
      SELECT s.oid::regclass AS sq, a.attname
      FROM pg_depend d JOIN pg_class s ON s.oid = d.objid AND s.relkind = 'S'
      JOIN pg_attribute a ON a.attrelid = d.refobjid AND a.attnum = d.refobjsubid
      WHERE d.refobjid = r.oid AND d.deptype = 'a'
    LOOP
      -- a sequence must stay in its table's schema: detach now, re-own after the move
      EXECUTE format('ALTER SEQUENCE %s OWNED BY NONE', seq.sq);
      seqs := seqs || format('ALTER SEQUENCE %s OWNED BY %I.%I.%I', seq.sq, r.nsp, r.rel, seq.attname);
    END LOOP;
    FOR trg IN SELECT pg_get_triggerdef(t.oid) AS def FROM pg_trigger t WHERE t.tgrelid = r.oid AND NOT t.tgisinternal LOOP
      EXECUTE replace(trg.def, format(' ON %I.%I ', r.nsp, r.rel), format(' ON %I.%I ', stage, r.rel));
    END LOOP;
    FOR trg IN SELECT a.grantee::regrole::text AS grantee, a.privilege_type
               FROM pg_class c2, aclexplode(c2.relacl) a WHERE c2.oid = r.oid AND a.grantee <> c2.relowner AND a.grantee <> 0 LOOP
      EXECUTE format('GRANT %s ON %I.%I TO %I', trg.privilege_type, stage, r.rel, trg.grantee);
    END LOOP;
    -- production tables belong to the application role, not the migrating superuser; the copy
    -- must too (a sequence can only be OWNED BY a table with the same owner, and FORCE RLS is
    -- about the owner)
    EXECUTE format('ALTER TABLE %I.%I OWNER TO %s', stage, r.rel, (SELECT relowner::regrole::text FROM pg_class WHERE oid = r.oid));
    EXECUTE format('DROP TABLE %I.%I', r.nsp, r.rel);
    EXECUTE format('ALTER TABLE %I.%I SET SCHEMA %I', stage, r.rel, r.nsp);
    FOR k IN 1..coalesce(cardinality(seqs), 0) LOOP EXECUTE seqs[k]; END LOOP;
    seqs := '{}';
    IF r.relrowsecurity THEN EXECUTE format('ALTER TABLE %I.%I ENABLE ROW LEVEL SECURITY', r.nsp, r.rel); END IF;
    IF r.relforcerowsecurity THEN EXECUTE format('ALTER TABLE %I.%I FORCE ROW LEVEL SECURITY', r.nsp, r.rel); END IF;
    PERFORM spike.log(p_run, 'B', p_phase, 'swap', r.nsp || '.' || r.rel, t0, l0);
    COMMIT;
  END LOOP;
  PERFORM spike.log(p_run, 'B', p_phase, 'swap (all)', NULL, tall, lall);
  COMMIT;
  CALL spike.epilogue(p_run, 'B', p_phase, p_like, p_fk_mode, p_policy_mode);
END $pr$;
