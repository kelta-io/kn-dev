-- Shared kn-outbox queue shape, qualified in the notification schema.
-- The platform queue remains empty; shared relay/dead-letter tools require all five tables.
CREATE TABLE notify.outbox (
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
ALTER TABLE notify.outbox ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY notify.outbox FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON notify.outbox FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE notify.outbox_dead (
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
ALTER TABLE notify.outbox_dead ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY notify.outbox_dead FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON notify.outbox_dead FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE notify.platform_outbox (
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
ALTER TABLE notify.platform_outbox ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY notify.platform_outbox FORCE ROW LEVEL SECURITY;

CREATE TABLE notify.platform_outbox_dead (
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
ALTER TABLE notify.platform_outbox_dead ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY notify.platform_outbox_dead FORCE ROW LEVEL SECURITY;

-- One row per partition, shared by both queues. The row count is the partition count every
-- process reads at startup (Q3); the rows must be exactly 0 to P - 1. Changing it is a migration
-- that runs only with both queues empty and every writer stopped.
CREATE TABLE notify.outbox_partition (
    partition smallint PRIMARY KEY,
    created_at timestamptz NOT NULL DEFAULT now()
);
ALTER TABLE notify.outbox_partition ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY notify.outbox_partition FORCE ROW LEVEL SECURITY;
INSERT INTO notify.outbox_partition (partition) SELECT generate_series(0, 15);
