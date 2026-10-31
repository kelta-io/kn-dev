-- Synthetic per-tenant schemas shaped like today's user-collection tables
-- (CollectionTableDdl: id/created_by/updated_by/record_type_id VARCHAR(36), timestamps, fields;
-- LOOKUP fields are VARCHAR(36) with an FK). No RLS, no tenant_id (schema per tenant).
-- Target (prod-shape/README.md): 1,255 tables, ~315 MB, 5,280 varchar(36) columns,
-- ~745,834 non-null varchar(36) values, all canonical UUIDs.
--   10 schemas x 125 tables, plus 5 extra tables in the first schema = 1,255 tables.
--   Every 5th table has one LOOKUP to the previous table (250); the 5 extras have two (10).
--   4 x 1,255 + 260 = 5,280 varchar(36) columns.
--   Rows per table follow a Zipf-like curve: ceil(21000 / rank^0.9).
\set ON_ERROR_STOP 1
SET client_min_messages = warning;

CREATE OR REPLACE PROCEDURE spike.gen_tenants(p_pad int) LANGUAGE plpgsql AS $pr$
DECLARE
  s int; i int; rank int := 0; nrows bigint; sch text; tbl text; prev text; cnt bigint;
  nref int;
BEGIN
  FOR s IN 1..10 LOOP
    sch := format('tn_%s', lpad(s::text, 2, '0'));
    EXECUTE format('DROP SCHEMA IF EXISTS %I CASCADE', sch);
    EXECUTE format('CREATE SCHEMA %I', sch);
    prev := NULL;
    FOR i IN 1..(CASE WHEN s = 1 THEN 130 ELSE 125 END) LOOP
      rank := rank + 1;
      tbl := format('obj_%s', lpad(i::text, 3, '0'));
      nref := CASE WHEN i > 125 THEN 2 WHEN i % 5 = 0 THEN 1 ELSE 0 END;
      EXECUTE format(
        'CREATE TABLE %I.%I (id VARCHAR(36) PRIMARY KEY, created_by VARCHAR(36), updated_by VARCHAR(36), '
        'created_at TIMESTAMP NOT NULL, updated_at TIMESTAMP NOT NULL, record_type_id VARCHAR(36), '
        '"name" VARCHAR(255), "description" TEXT, "amount" NUMERIC(18,2), "status" VARCHAR(255)%s%s)',
        sch, tbl,
        CASE WHEN nref >= 1 THEN format(', "ref_a" VARCHAR(36) REFERENCES %I.%I(id) ON DELETE SET NULL', sch, prev) ELSE '' END,
        CASE WHEN nref >= 2 THEN format(', "ref_b" VARCHAR(36) REFERENCES %I.%I(id) ON DELETE SET NULL', sch, 'obj_001') ELSE '' END);
      nrows := ceil(21000 / power(rank, 0.9));
      IF nref = 0 THEN
        EXECUTE format(
          'INSERT INTO %I.%I (id, created_by, updated_by, created_at, updated_at, "name", "description", "amount", "status") '
          'SELECT gen_random_uuid()::text, gen_random_uuid()::text, gen_random_uuid()::text, now() - g * interval ''1 minute'', now(), '
          '''Record '' || g, substr((SELECT b FROM spike.pool WHERE i = g %% 2048), 1 + g %% 97, %s), g, ''Open'' '
          'FROM generate_series(1, %s) g', sch, tbl, p_pad, nrows);
      ELSE
        EXECUTE format('SELECT count(*) FROM %I.%I', sch, prev) INTO cnt;
        EXECUTE format(
          'INSERT INTO %I.%I (id, created_by, updated_by, created_at, updated_at, "name", "description", "amount", "status", "ref_a"%s) '
          'SELECT gen_random_uuid()::text, gen_random_uuid()::text, gen_random_uuid()::text, now() - g * interval ''1 minute'', now(), '
          '''Record '' || g, substr((SELECT b FROM spike.pool WHERE i = g %% 2048), 1 + g %% 97, %s), g, ''Open'', p.id%s '
          'FROM generate_series(1, %s) g '
          'JOIN (SELECT id, (row_number() OVER ()) - 1 AS rn FROM %I.%I) p ON p.rn = (g * 7919) %% %s '
          '%s',
          sch, tbl,
          CASE WHEN nref >= 2 THEN ', "ref_b"' ELSE '' END,
          p_pad,
          CASE WHEN nref >= 2 THEN ', q.id' ELSE '' END,
          nrows, sch, prev, cnt,
          CASE WHEN nref >= 2 THEN format('JOIN (SELECT id, (row_number() OVER ()) - 1 AS rn FROM %I.obj_001) q ON q.rn = (g * 104729) %% (SELECT count(*) FROM %I.obj_001)', sch, sch) ELSE '' END);
      END IF;
      IF i <= 125 THEN prev := tbl; END IF;
    END LOOP;
    COMMIT;
  END LOOP;
END $pr$;

CALL spike.gen_tenants(:pad);
