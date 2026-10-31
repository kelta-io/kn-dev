-- Prod tables that the snapshot's worker/ai migrations do not create.
--
-- module_async_task: V223 on current main (after the snapshot). DDL copied from there, with the
-- pinned policy form V224 writes.
CREATE TABLE IF NOT EXISTS module_async_task (
    id character varying(36) NOT NULL,
    tenant_id character varying(36) NOT NULL,
    tenant_module_id character varying(36) NOT NULL,
    execution_id character varying(36) NOT NULL,
    step_name text NOT NULL,
    attempt integer NOT NULL,
    action_key character varying(100) NOT NULL,
    token_hash character varying(64) NOT NULL,
    status character varying(20) DEFAULT 'PENDING' NOT NULL,
    outcome jsonb,
    expires_at timestamp with time zone NOT NULL,
    last_heartbeat_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    completed_at timestamp with time zone,
    CONSTRAINT module_async_task_pkey PRIMARY KEY (id),
    CONSTRAINT uq_module_async_task_token UNIQUE (token_hash),
    CONSTRAINT chk_module_async_task_status CHECK (status IN ('PENDING', 'COMPLETED', 'EXPIRED')),
    CONSTRAINT fk_module_async_task_module FOREIGN KEY (tenant_module_id)
        REFERENCES tenant_module (id) ON DELETE CASCADE,
    CONSTRAINT fk_module_async_task_execution FOREIGN KEY (execution_id)
        REFERENCES flow_execution (id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_module_async_task_execution ON module_async_task (execution_id);
CREATE INDEX IF NOT EXISTS idx_module_async_task_module ON module_async_task (tenant_module_id);
ALTER TABLE module_async_task ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY module_async_task FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON module_async_task FOR ALL
    USING ((tenant_id)::text = COALESCE((SELECT kelta_pinned_tenant()), current_setting('app.current_tenant_id'::text, true)))
    WITH CHECK ((tenant_id)::text = COALESCE((SELECT kelta_pinned_tenant()), current_setting('app.current_tenant_id'::text, true)));
CREATE POLICY admin_bypass ON module_async_task
    USING ((SELECT kelta_pinned_tenant()) IS NULL AND current_setting('app.current_tenant_id'::text, true) = ''::text);

-- emf_migrations: legacy twin of kelta_migrations in prod (1 varchar(36) column, 2 policies).
-- No migration in the snapshot creates it; the kelta_migrations shape is assumed.
CREATE TABLE IF NOT EXISTS emf_migrations (LIKE kelta_migrations INCLUDING DEFAULTS INCLUDING CONSTRAINTS);
CREATE SEQUENCE IF NOT EXISTS emf_migrations_id_seq OWNED BY emf_migrations.id;
ALTER TABLE emf_migrations ALTER COLUMN id SET DEFAULT nextval('emf_migrations_id_seq');
ALTER TABLE emf_migrations ADD CONSTRAINT emf_migrations_pkey PRIMARY KEY (id);
CREATE INDEX IF NOT EXISTS idx_emf_migrations_tenant ON emf_migrations (tenant_id);
ALTER TABLE emf_migrations ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY emf_migrations FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON emf_migrations FOR ALL
    USING ((tenant_id)::text = COALESCE((SELECT kelta_pinned_tenant()), current_setting('app.current_tenant_id'::text, true)));
CREATE POLICY admin_bypass ON emf_migrations
    USING ((SELECT kelta_pinned_tenant()) IS NULL AND current_setting('app.current_tenant_id'::text, true) = ''::text);

-- Flyway history tables (no id columns; created by Flyway, not by a migration).
CREATE TABLE IF NOT EXISTS flyway_schema_history (
    installed_rank integer NOT NULL PRIMARY KEY, version varchar(50), description varchar(200) NOT NULL,
    type varchar(20) NOT NULL, script varchar(1000) NOT NULL, checksum integer,
    installed_by varchar(100) NOT NULL, installed_on timestamp NOT NULL DEFAULT now(),
    execution_time integer NOT NULL, success boolean NOT NULL);
CREATE TABLE IF NOT EXISTS ai_flyway_schema_history (LIKE flyway_schema_history INCLUDING ALL);
