-- Benchmark fixtures: 10,000 sampled keys (text and uuid forms) and a non-superuser app role
-- for the RLS checks. The role is cluster-wide; the grants travel with the template.
\set ON_ERROR_STOP 1
SET client_min_messages = warning;
DROP TABLE IF EXISTS spike.sample;
CREATE TABLE spike.sample AS
SELECT row_number() OVER () AS n, e.id AS exec_id, e.id::uuid AS exec_uuid,
       e.flow_id, e.flow_id::uuid AS flow_uuid, e.tenant_id, e.tenant_id::uuid AS tenant_uuid
FROM (SELECT * FROM flow_execution ORDER BY md5(id) LIMIT 10000) e;
ALTER TABLE spike.sample ADD PRIMARY KEY (n);
DROP TABLE IF EXISTS spike.sample_step;
CREATE TABLE spike.sample_step AS
SELECT row_number() OVER () AS n, s.id AS step_id
FROM (SELECT id FROM flow_step_log TABLESAMPLE SYSTEM (5) ORDER BY md5(id) LIMIT 10000) s;
ALTER TABLE spike.sample_step ADD PRIMARY KEY (n);

DO $$ BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'kn_app') THEN
    CREATE ROLE kn_app LOGIN PASSWORD 'kn_app' NOSUPERUSER NOBYPASSRLS;
  END IF;
END $$;
GRANT USAGE ON SCHEMA public, spike TO kn_app;
GRANT SELECT ON ALL TABLES IN SCHEMA public TO kn_app;
GRANT SELECT ON spike.sample TO kn_app;
GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA public TO kn_app;
