-- kn-identity's own outbox (spec p1/09b → kn-identity's outbox; O2, X3): spec 05's queue tables
-- in schema `identity`, written out once from kn-sdk-rust `kn-outbox/sql/outbox.sql` (v0.11.0)
-- with every table qualified. kn-identity's relay drains them (`kn_outbox::QueueSchema::named`);
-- only the tenant queue is used, since every revocation marker is written in the revoking
-- `TenantTx`. `kn_outbox::testing::check_queue_tables_in` checks this shape against kn-outbox's,
-- and the queue tables are `check_catalog` exceptions (`catalog_exceptions_in`), as core's are.
--
-- No grant here: as for the tables of 0001, the app role gets DML through kn_platform's default
-- privileges and USAGE on the schema from 0001.

CREATE TABLE identity.outbox (
    partition smallint NOT NULL,
    seq bigint GENERATED ALWAYS AS IDENTITY,
    id uuid NOT NULL,
    tenant_id uuid NOT NULL REFERENCES public.tenant (id) ON DELETE RESTRICT,
    kind text NOT NULL,
    headers jsonb NOT NULL,
    payload bytea NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (partition, seq)
) WITH (autovacuum_vacuum_scale_factor = 0, autovacuum_vacuum_threshold = 5000,
        autovacuum_vacuum_cost_delay = 0);
ALTER TABLE identity.outbox ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY identity.outbox FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON identity.outbox FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE identity.outbox_dead (
    partition smallint NOT NULL,
    seq bigint PRIMARY KEY,
    id uuid NOT NULL,
    tenant_id uuid NOT NULL REFERENCES public.tenant (id) ON DELETE RESTRICT,
    kind text NOT NULL,
    headers jsonb NOT NULL,
    payload bytea NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    dead_at timestamptz NOT NULL DEFAULT now(),
    reason text NOT NULL
);
ALTER TABLE identity.outbox_dead ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY identity.outbox_dead FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON identity.outbox_dead FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE identity.platform_outbox (
    partition smallint NOT NULL,
    seq bigint GENERATED ALWAYS AS IDENTITY,
    id uuid NOT NULL,
    kind text NOT NULL,
    headers jsonb NOT NULL,
    payload bytea NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (partition, seq)
) WITH (autovacuum_vacuum_scale_factor = 0, autovacuum_vacuum_threshold = 5000,
        autovacuum_vacuum_cost_delay = 0);
ALTER TABLE identity.platform_outbox ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY identity.platform_outbox FORCE ROW LEVEL SECURITY;

CREATE TABLE identity.platform_outbox_dead (
    partition smallint NOT NULL,
    seq bigint PRIMARY KEY,
    id uuid NOT NULL,
    kind text NOT NULL,
    headers jsonb NOT NULL,
    payload bytea NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    dead_at timestamptz NOT NULL DEFAULT now(),
    reason text NOT NULL
);
ALTER TABLE identity.platform_outbox_dead ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY identity.platform_outbox_dead FORCE ROW LEVEL SECURITY;

-- One row per partition, shared by both queues. The row count is the partition count every
-- process reads at startup (Q3); the rows must be exactly 0 to P - 1. Changing it is a migration
-- that runs only with both queues empty and every writer stopped.
CREATE TABLE identity.outbox_partition (
    partition smallint PRIMARY KEY,
    created_at timestamptz NOT NULL DEFAULT now()
);
ALTER TABLE identity.outbox_partition ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY identity.outbox_partition FORCE ROW LEVEL SECURITY;
INSERT INTO identity.outbox_partition (partition) SELECT generate_series(0, 15);
