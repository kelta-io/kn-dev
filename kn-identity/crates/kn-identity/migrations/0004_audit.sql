-- The audit log's source side in kn-identity (spec p2/11 → Storage, Durable transfer, Coalescing):
-- the pending records (`kn-audit`'s `sql/pending.sql`, written out once in schema `identity`), the
-- coalescing windows, and the audit queue in a schema of its own, `identity_audit_queue`, so a full
-- `KN_AUDIT` never stalls revocation markers on `identity.outbox`. `identity_audit_queue` holds
-- kn-outbox's five queue tables, as 0002 does; `check_queue_tables_in` checks them. kn-identity has
-- no platform records, so only the tenant queue is used.
--
-- A pinned role (spec 02 Q3) gets no privilege here: the app role gets DML through kn_platform's
-- default privileges and USAGE on the schema below, as for 0001.

CREATE SCHEMA identity_audit_queue;
DO $$
BEGIN
    EXECUTE format('GRANT USAGE ON SCHEMA identity_audit_queue TO %I', session_user);
END
$$;

-- The pending-delivery evidence: a row is deleted only after core answers STORED for its digest.
CREATE TABLE identity.audit_pending (
    event_id uuid NOT NULL,
    tenant_id uuid NOT NULL REFERENCES public.tenant (id) ON DELETE RESTRICT,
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
CREATE INDEX audit_pending_tenant_lane ON identity.audit_pending (tenant_id, lane);
CREATE INDEX audit_pending_tenant_due ON identity.audit_pending (tenant_id, next_attempt_at);
ALTER TABLE identity.audit_pending ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY identity.audit_pending FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON identity.audit_pending FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

-- One row per open coalescing window. The first attempt inserts it with its first event and pending
-- record; a repeat increments `observed`, which counts the first attempt too. The closer deletes it
-- in the transaction of its closed event, and the row's attribution values go with it.
CREATE TABLE identity.audit_window (
    window_id uuid NOT NULL,
    tenant_id uuid NOT NULL REFERENCES public.tenant (id) ON DELETE RESTRICT,
    key_hash bytea NOT NULL,
    event_type text NOT NULL,
    reason text,
    aggregate boolean NOT NULL,
    login text,
    user_id uuid,
    target jsonb,
    client_ip text,
    first_event_id uuid NOT NULL,
    closed_event_id uuid NOT NULL,
    observed bigint NOT NULL,
    ends_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, window_id),
    UNIQUE (tenant_id, key_hash)
);
CREATE INDEX audit_window_tenant_ends ON identity.audit_window (tenant_id, ends_at);
ALTER TABLE identity.audit_window ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY identity.audit_window FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON identity.audit_window FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE identity_audit_queue.outbox (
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
ALTER TABLE identity_audit_queue.outbox ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY identity_audit_queue.outbox FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON identity_audit_queue.outbox FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE identity_audit_queue.outbox_dead (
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
ALTER TABLE identity_audit_queue.outbox_dead ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY identity_audit_queue.outbox_dead FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON identity_audit_queue.outbox_dead FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE identity_audit_queue.platform_outbox (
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
ALTER TABLE identity_audit_queue.platform_outbox ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY identity_audit_queue.platform_outbox FORCE ROW LEVEL SECURITY;

CREATE TABLE identity_audit_queue.platform_outbox_dead (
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
ALTER TABLE identity_audit_queue.platform_outbox_dead ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY identity_audit_queue.platform_outbox_dead FORCE ROW LEVEL SECURITY;

-- One row per partition, shared by both queues. The row count is the partition count every
-- process reads at startup (Q3); the rows must be exactly 0 to P - 1. Changing it is a migration
-- that runs only with both queues empty and every writer stopped.
CREATE TABLE identity_audit_queue.outbox_partition (
    partition smallint PRIMARY KEY,
    created_at timestamptz NOT NULL DEFAULT now()
);
ALTER TABLE identity_audit_queue.outbox_partition ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY identity_audit_queue.outbox_partition FORCE ROW LEVEL SECURITY;
INSERT INTO identity_audit_queue.outbox_partition (partition) SELECT generate_series(0, 15);
