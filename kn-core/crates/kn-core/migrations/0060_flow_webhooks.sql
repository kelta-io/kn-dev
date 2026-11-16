-- Kelta Next core schema 0060 (spec p3/14): inbound webhooks.
--
-- `flow_run.trigger_delivery` is the `flow-runs` attribute `triggerDelivery`: the verified
-- `webhook-id` of the delivery that started a run, unique per flow (C10), so a redelivery starts
-- no second run. A retry does not copy it. `flow_run_queued` counts a flow's `QUEUED` runs for
-- `flows.webhook.max-queued-runs` (C9).
--
-- A verified read of the verify-only capability `flows.webhook` (C5) coalesces in migration 0059's
-- `credential_read_window` (spec p3/15 C12), with the principal `system`.

-- PostgreSQL's regular expressions cap a bound at 255, so the length is its own check.
ALTER TABLE flow_run ADD COLUMN trigger_delivery text
    CHECK (trigger_delivery ~ '^[A-Za-z0-9_-]+$' AND char_length(trigger_delivery) <= 256);
CREATE UNIQUE INDEX flow_run_trigger_delivery ON flow_run (tenant_id, flow_id, trigger_delivery)
    WHERE trigger_delivery IS NOT NULL;
CREATE INDEX flow_run_queued ON flow_run (tenant_id, flow_id) WHERE status = 'QUEUED';
