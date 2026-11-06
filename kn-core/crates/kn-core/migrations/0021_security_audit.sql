-- Kelta Next core schema 0021 (spec p2/11): the security audit log. `event_type` is the catalog,
-- `audit_event` and `platform_audit_event` the log, `audit_receipt` and `platform_audit_receipt`
-- the writer's durable dedup ledger, `audit_intake_key` intake's, `audit_pending` and
-- `platform_audit_pending` each source's durable handoff, `audit_storage_usage` the watermark's
-- count, and the dead letters the work consumer's. A pinned role gets no privilege on any of them.

CREATE TABLE event_type (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100),
    display_name text NOT NULL,
    description text NOT NULL,
    category text NOT NULL,
    scope text NOT NULL,
    stream text NOT NULL,
    subject text NOT NULL,
    payload_schema text NOT NULL,
    producers jsonb NOT NULL CHECK (jsonb_typeof(producers) = 'array'),
    audit boolean NOT NULL DEFAULT false,
    severity text,
    lane text,
    details_schema jsonb,
    since text,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);

CREATE TABLE audit_event (
    id uuid NOT NULL,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    occurred_at timestamptz NOT NULL,
    event_type text NOT NULL,
    category text NOT NULL,
    severity text NOT NULL,
    actor_type text NOT NULL,
    actor_id uuid,
    actor_login text,
    user_id uuid,
    target_type text,
    target_id text,
    target_name text,
    client_ip text,
    user_agent text,
    correlation_id text,
    details jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    PRIMARY KEY (tenant_id, id)
);
CREATE INDEX audit_event_tenant_occurred ON audit_event (tenant_id, occurred_at DESC, id DESC);
CREATE INDEX audit_event_tenant_user ON audit_event (tenant_id, user_id, occurred_at DESC);
CREATE INDEX audit_event_tenant_category ON audit_event (tenant_id, category, occurred_at DESC);

CREATE TABLE platform_audit_event (
    id uuid PRIMARY KEY,
    occurred_at timestamptz NOT NULL,
    event_type text NOT NULL,
    category text NOT NULL,
    severity text NOT NULL,
    actor_type text NOT NULL,
    actor_user_id uuid,
    actor_tenant_id uuid,
    target_tenant_id uuid,
    target_type text,
    target_id text,
    target_name text,
    client_ip text,
    user_agent text,
    correlation_id text,
    details jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid
);
CREATE INDEX platform_audit_event_occurred ON platform_audit_event (occurred_at DESC, id DESC);

CREATE TABLE audit_receipt (
    event_id uuid NOT NULL,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    producer text NOT NULL,
    digest bytea NOT NULL,
    window_id uuid,
    phase text,
    stored_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, event_id)
);
CREATE UNIQUE INDEX audit_receipt_window ON audit_receipt (tenant_id, window_id, phase) WHERE window_id IS NOT NULL;

CREATE TABLE platform_audit_receipt (
    event_id uuid PRIMARY KEY,
    producer text NOT NULL,
    digest bytea NOT NULL,
    window_id uuid,
    phase text,
    stored_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX platform_audit_receipt_window ON platform_audit_receipt (window_id, phase) WHERE window_id IS NOT NULL;

CREATE TABLE audit_intake_key (
    event_id uuid NOT NULL,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    digest bytea NOT NULL,
    window_id uuid,
    phase text,
    accepted_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, event_id)
);
CREATE UNIQUE INDEX audit_intake_key_window ON audit_intake_key (tenant_id, window_id, phase) WHERE window_id IS NOT NULL;

CREATE TABLE audit_storage_usage (
    tenant_id uuid PRIMARY KEY REFERENCES tenant (id) ON DELETE RESTRICT,
    stored_bytes bigint NOT NULL DEFAULT 0,
    stored_rows bigint NOT NULL DEFAULT 0,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE event_dead_letter (
    id uuid NOT NULL,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    consumer text NOT NULL,
    stream text NOT NULL,
    stream_seq bigint NOT NULL,
    subject text NOT NULL,
    event_id uuid,
    headers jsonb NOT NULL,
    payload bytea NOT NULL,
    deliveries integer NOT NULL,
    last_error text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, consumer, stream, stream_seq)
);

CREATE TABLE platform_event_dead_letter (
    id uuid PRIMARY KEY,
    consumer text NOT NULL,
    stream text NOT NULL,
    stream_seq bigint NOT NULL,
    subject text NOT NULL,
    event_id uuid,
    headers jsonb NOT NULL,
    payload bytea NOT NULL,
    deliveries integer NOT NULL,
    last_error text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (consumer, stream, stream_seq)
);

CREATE TABLE audit_pending (
    event_id uuid NOT NULL,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    lane text NOT NULL,
    producer text NOT NULL,
    schema_version text NOT NULL,
    digest bytea NOT NULL,
    payload bytea NOT NULL,
    platform_actor text,
    charged_bytes bigint NOT NULL,
    next_attempt_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, event_id)
);
CREATE INDEX audit_pending_tenant_lane ON audit_pending (tenant_id, lane);
CREATE INDEX audit_pending_tenant_due ON audit_pending (tenant_id, next_attempt_at);
ALTER TABLE audit_pending ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY audit_pending FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON audit_pending FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE platform_audit_pending (
    event_id uuid PRIMARY KEY,
    producer text NOT NULL,
    schema_version text NOT NULL,
    digest bytea NOT NULL,
    payload bytea NOT NULL,
    charged_bytes bigint NOT NULL,
    next_attempt_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
ALTER TABLE platform_audit_pending ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY platform_audit_pending FORCE ROW LEVEL SECURITY;

DO $$
DECLARE
    name text;
BEGIN
    FOREACH name IN ARRAY ARRAY['event_type', 'audit_event', 'audit_receipt', 'audit_intake_key', 'audit_storage_usage', 'event_dead_letter'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', name);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', name);
        EXECUTE format($p$CREATE POLICY tenant_isolation ON %I FOR ALL
            USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
            WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))$p$, name);
    END LOOP;
    FOREACH name IN ARRAY ARRAY['platform_audit_event', 'platform_audit_receipt', 'platform_event_dead_letter'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', name);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', name);
    END LOOP;
END $$;

-- The audit queue (spec p2/11 → Audit has its own queue): kn-outbox's five queue tables in their
-- own schema, written out once from kn-outbox/sql/outbox.sql, so a full KN_AUDIT stalls audit
-- delivery alone. The app role gets DML through kn_platform's default privileges.
CREATE SCHEMA audit_queue;
DO $$ BEGIN EXECUTE format('GRANT USAGE ON SCHEMA audit_queue TO %I', session_user); END $$;
CREATE TABLE audit_queue.outbox (
    partition smallint NOT NULL,
    seq bigint GENERATED ALWAYS AS IDENTITY,
    id uuid NOT NULL,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    kind text NOT NULL,
    headers jsonb NOT NULL,
    payload bytea NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (partition, seq)
) WITH (autovacuum_vacuum_scale_factor = 0, autovacuum_vacuum_threshold = 5000,
        autovacuum_vacuum_cost_delay = 0);
ALTER TABLE audit_queue.outbox ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY audit_queue.outbox FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON audit_queue.outbox FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE audit_queue.outbox_dead (
    partition smallint NOT NULL,
    seq bigint PRIMARY KEY,
    id uuid NOT NULL,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    kind text NOT NULL,
    headers jsonb NOT NULL,
    payload bytea NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    dead_at timestamptz NOT NULL DEFAULT now(),
    reason text NOT NULL
);
ALTER TABLE audit_queue.outbox_dead ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY audit_queue.outbox_dead FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON audit_queue.outbox_dead FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE audit_queue.platform_outbox (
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
ALTER TABLE audit_queue.platform_outbox ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY audit_queue.platform_outbox FORCE ROW LEVEL SECURITY;

CREATE TABLE audit_queue.platform_outbox_dead (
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
ALTER TABLE audit_queue.platform_outbox_dead ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY audit_queue.platform_outbox_dead FORCE ROW LEVEL SECURITY;

-- One row per partition, shared by both queues. The row count is the partition count every
-- process reads at startup (Q3); the rows must be exactly 0 to P - 1. Changing it is a migration
-- that runs only with both queues empty and every writer stopped.
CREATE TABLE audit_queue.outbox_partition (
    partition smallint PRIMARY KEY,
    created_at timestamptz NOT NULL DEFAULT now()
);
ALTER TABLE audit_queue.outbox_partition ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY audit_queue.outbox_partition FORCE ROW LEVEL SECURITY;
INSERT INTO audit_queue.outbox_partition (partition) SELECT generate_series(0, 15);
