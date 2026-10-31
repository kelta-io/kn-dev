-- Sizes (MB) of the five biggest converted public tables and totals per scope.
\pset footer off
SELECT c.relname AS "table",
       round(pg_relation_size(c.oid) / 1048576.0, 1) AS heap_mb,
       round((pg_total_relation_size(c.oid) - pg_relation_size(c.oid) - pg_indexes_size(c.oid)) / 1048576.0, 1) AS toast_mb,
       round(pg_indexes_size(c.oid) / 1048576.0, 1) AS index_mb,
       round(pg_total_relation_size(c.oid) / 1048576.0, 1) AS total_mb
FROM pg_class c
WHERE c.oid IN ('public.flow_step_log'::regclass, 'public.flow_execution'::regclass, 'public.setup_audit_trail'::regclass,
                'public.record_version'::regclass, 'public.security_audit_log'::regclass)
ORDER BY pg_total_relation_size(c.oid) DESC;

SELECT i.indexrelid::regclass AS "index (flow_step_log, setup_audit_trail)", round(pg_relation_size(i.indexrelid) / 1048576.0, 1) AS mb
FROM pg_index i WHERE i.indrelid IN ('public.flow_step_log'::regclass, 'public.setup_audit_trail'::regclass) ORDER BY 1;

SELECT CASE WHEN n.nspname = 'public' THEN 'public' ELSE 'tenant schemas' END AS scope,
       round(sum(pg_relation_size(c.oid)) / 1048576.0) AS heap_mb,
       round(sum(pg_indexes_size(c.oid)) / 1048576.0) AS index_mb,
       round(sum(pg_total_relation_size(c.oid)) / 1048576.0) AS total_mb
FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
WHERE c.relkind = 'r' AND (n.nspname = 'public' OR n.nspname LIKE 'tn\_%')
GROUP BY 1 ORDER BY 1;
