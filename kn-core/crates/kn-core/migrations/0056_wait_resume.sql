-- Kelta Next core schema 0056 (spec p3/08): wait and resume. A waiting run shows what it waits
-- for in `waiting` (served as flow-runs `waiting`); its step is `WAITING`, and a step a cancel or
-- a run's end leaves open is `CANCELLED` or `FAILED`. A flow declares the signals its waits wait
-- for in `signals`. `flow_signal` is the `flow-signals` log: one row per signal sent to a root
-- run, `PENDING` until a wait takes it, `DISCARDED` when the run ends first; its rows go with
-- their run.

ALTER TABLE flow ADD COLUMN signals jsonb CHECK (signals IS NULL OR jsonb_typeof(signals) = 'object');

ALTER TABLE flow_run ADD COLUMN waiting jsonb;
-- The waits of a run tree, oldest first: a signal's delivery (C9).
CREATE INDEX flow_run_waiting ON flow_run (tenant_id, root_run_id, step_started_at) WHERE status = 'WAITING';

ALTER TABLE flow_run_step DROP CONSTRAINT flow_run_step_status_check;
ALTER TABLE flow_run_step ADD CONSTRAINT flow_run_step_status_check
    CHECK (status IN ('RUNNING', 'WAITING', 'SUCCEEDED', 'FAILED', 'CANCELLED'));

CREATE TABLE flow_signal (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    run_id uuid NOT NULL,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 63),
    key text CHECK (char_length(key) BETWEEN 1 AND 200),
    payload jsonb,
    status text NOT NULL CHECK (status IN ('PENDING', 'DELIVERED', 'DISCARDED')),
    delivered_to_id uuid,
    delivered_at timestamptz,
    sent_by_id uuid,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, run_id) REFERENCES flow_run (tenant_id, id) ON DELETE CASCADE
);
-- A run's signals in order (its related link, filter[run]).
CREATE INDEX flow_signal_run ON flow_signal (tenant_id, run_id, created_at);
-- A starting wait's oldest pending signal of its name (C9).
CREATE INDEX flow_signal_pending ON flow_signal (tenant_id, run_id, name, created_at) WHERE status = 'PENDING';
ALTER TABLE flow_signal ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY flow_signal FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON flow_signal FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
