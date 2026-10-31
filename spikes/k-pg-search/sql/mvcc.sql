-- MVCC visibility of the BM25 index. Runs as the superuser. The main session reads as kn_app
-- (SET LOCAL ROLE, tenant bound); a second session (dblink, as kn_app) holds writes open.
\set ON_ERROR_STOP on
\pset pager off
SET paradedb.planner_warnings = off;
CREATE EXTENSION IF NOT EXISTS dblink;
DROP TABLE IF EXISTS public.mvcc_checks;
CREATE TABLE public.mvcc_checks (n serial, check_name text, pass boolean, detail text);
SELECT id AS t FROM mt.tenants WHERE n = 3 \gset
DELETE FROM mt.si_bm25 WHERE search_content ~ 'zqxmvcc';
SELECT dblink_connect('s2', 'host=127.0.0.1 dbname=kn_spike user=kn_app password=kn_app');
-- hits(word): matches the bound tenant sees for `word` on the TopK path.
CREATE OR REPLACE FUNCTION public.hits(word text) RETURNS bigint LANGUAGE sql AS $$
  SELECT count(*) FROM (SELECT id FROM mt.si_bm25 WHERE search_content ||| word
                        ORDER BY pdb.score(id) DESC, id LIMIT 10000) s $$;
CREATE OR REPLACE FUNCTION public.s2(sql text) RETURNS void LANGUAGE sql AS $$ SELECT dblink_exec('s2', sql) $$;
CREATE OR REPLACE FUNCTION public.ins(tid text, word text) RETURNS text LANGUAGE sql AS $$
  SELECT format($i$INSERT INTO mt.si_bm25 (id, tenant_id, collection_id, collection_name, record_id, search_content)
                   VALUES (gen_random_uuid()::text, %L, gen_random_uuid()::text, 'notes', gen_random_uuid()::text, %L)$i$,
                tid, 'mvcc probe ' || word) $$;
CREATE OR REPLACE FUNCTION public.bind(tid text) RETURNS void LANGUAGE sql AS $$
  SELECT set_config('app.current_tenant_id', tid, true); SELECT NULL::void $$;
\set rd 'BEGIN; SET LOCAL ROLE kn_app; SELECT bind(:''t'') \\g /dev/null'

-- M1 uncommitted insert is invisible to other sessions, visible after commit.
SELECT s2('BEGIN'), s2(format('SET LOCAL app.current_tenant_id = %L', :'t')), s2(ins(:'t', 'zqxmvccone'));
:rd
SELECT hits('zqxmvccone') AS before_commit \gset
COMMIT;
SELECT s2('COMMIT');
:rd
SELECT hits('zqxmvccone') AS after_commit \gset
COMMIT;
INSERT INTO mvcc_checks (check_name, pass, detail) VALUES ('M1 uncommitted insert invisible to others, visible after commit',
  :before_commit = 0 AND :after_commit = 1, format('before %s, after %s', :before_commit, :after_commit));

-- M2 a transaction sees its own uncommitted insert.
BEGIN; SET LOCAL ROLE kn_app; SELECT bind(:'t') \g /dev/null
INSERT INTO mt.si_bm25 (id, tenant_id, collection_id, collection_name, record_id, search_content)
VALUES (gen_random_uuid()::text, :'t', gen_random_uuid()::text, 'notes', gen_random_uuid()::text, 'mvcc probe zqxmvccown');
SELECT hits('zqxmvccown') AS own \gset
ROLLBACK;
:rd
SELECT hits('zqxmvccown') AS after_rb \gset
COMMIT;
INSERT INTO mvcc_checks (check_name, pass, detail) VALUES ('M2 own uncommitted insert visible in its transaction, gone after rollback',
  :own = 1 AND :after_rb = 0, format('own %s, after rollback %s', :own, :after_rb));

-- M3 a rolled-back insert never shows, before or after VACUUM.
SELECT s2('BEGIN'), s2(format('SET LOCAL app.current_tenant_id = %L', :'t')), s2(ins(:'t', 'zqxmvcctwo')), s2('ROLLBACK');
:rd
SELECT hits('zqxmvcctwo') AS after_rb \gset
COMMIT;
VACUUM mt.si_bm25;
:rd
SELECT hits('zqxmvcctwo') AS after_vac \gset
COMMIT;
INSERT INTO mvcc_checks (check_name, pass, detail) VALUES ('M3 rolled-back insert never visible (before and after VACUUM)',
  :after_rb = 0 AND :after_vac = 0, format('after rollback %s, after vacuum %s', :after_rb, :after_vac));

-- M4 uncommitted update: others see the old text only; after commit the new text only.
SELECT s2('BEGIN'), s2(format('SET LOCAL app.current_tenant_id = %L', :'t')),
       s2($u$UPDATE mt.si_bm25 SET search_content = 'mvcc probe zqxmvccfour' WHERE search_content = 'mvcc probe zqxmvccone'$u$);
:rd
SELECT hits('zqxmvccone') AS old_before, hits('zqxmvccfour') AS new_before \gset
COMMIT;
SELECT s2('COMMIT');
:rd
SELECT hits('zqxmvccone') AS old_after, hits('zqxmvccfour') AS new_after \gset
COMMIT;
INSERT INTO mvcc_checks (check_name, pass, detail) VALUES ('M4 uncommitted update: old text until commit, new text after',
  :old_before = 1 AND :new_before = 0 AND :old_after = 0 AND :new_after = 1,
  format('before: old %s new %s; after: old %s new %s', :old_before, :new_before, :old_after, :new_after));

-- M5 uncommitted delete: still visible to others; gone after commit.
SELECT s2('BEGIN'), s2(format('SET LOCAL app.current_tenant_id = %L', :'t')),
       s2($d$DELETE FROM mt.si_bm25 WHERE search_content = 'mvcc probe zqxmvccfour'$d$);
:rd
SELECT hits('zqxmvccfour') AS before_commit \gset
COMMIT;
SELECT s2('COMMIT');
:rd
SELECT hits('zqxmvccfour') AS after_commit \gset
COMMIT;
INSERT INTO mvcc_checks (check_name, pass, detail) VALUES ('M5 uncommitted delete still visible to others, gone after commit',
  :before_commit = 1 AND :after_commit = 0, format('before %s, after %s', :before_commit, :after_commit));

-- M6 REPEATABLE READ: a snapshot taken before a concurrent commit does not see it.
BEGIN ISOLATION LEVEL REPEATABLE READ; SET LOCAL ROLE kn_app; SELECT bind(:'t') \g /dev/null
SELECT hits('zqxmvccfive') AS snap1 \gset
SELECT s2('BEGIN'), s2(format('SET LOCAL app.current_tenant_id = %L', :'t')), s2(ins(:'t', 'zqxmvccfive')), s2('COMMIT');
SELECT hits('zqxmvccfive') AS snap2 \gset
COMMIT;
:rd
SELECT hits('zqxmvccfive') AS fresh \gset
COMMIT;
INSERT INTO mvcc_checks (check_name, pass, detail) VALUES ('M6 REPEATABLE READ snapshot ignores a concurrent commit; a new snapshot sees it',
  :snap1 = 0 AND :snap2 = 0 AND :fresh = 1, format('snapshot %s then %s, fresh %s', :snap1, :snap2, :fresh));

-- M7 5,000 uncommitted rows (past mutable_segment_rows = 1000, so segments get written):
-- invisible to others, and nothing remains after rollback.
SELECT s2('BEGIN'), s2(format('SET LOCAL app.current_tenant_id = %L', :'t')),
       s2(format($b$INSERT INTO mt.si_bm25 (id, tenant_id, collection_id, collection_name, record_id, search_content)
                    SELECT gen_random_uuid()::text, %L, gen_random_uuid()::text, 'notes', gen_random_uuid()::text,
                           'mvcc probe zqxmvccbulk ' || g FROM generate_series(1, 5000) g$b$, :'t'));
:rd
SELECT hits('zqxmvccbulk') AS before_rb \gset
COMMIT;
SELECT s2('ROLLBACK');
:rd
SELECT hits('zqxmvccbulk') AS after_rb \gset
COMMIT;
INSERT INTO mvcc_checks (check_name, pass, detail) VALUES ('M7 5,000 uncommitted rows invisible to others; none after rollback',
  :before_rb = 0 AND :after_rb = 0, format('before %s, after rollback %s', :before_rb, :after_rb));

SELECT dblink_disconnect('s2');
DELETE FROM mt.si_bm25 WHERE search_content ~ 'zqxmvcc';
VACUUM mt.si_bm25;
SELECT n, CASE WHEN pass THEN 'PASS' ELSE 'FAIL' END AS result, check_name, detail FROM mvcc_checks ORDER BY n;
