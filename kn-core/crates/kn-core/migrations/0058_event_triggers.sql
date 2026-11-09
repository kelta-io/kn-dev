-- Event triggers (kn-dev spec p3/09): flows started by events of triggerable `event-types`
-- entries on `KELTA_EVENTS`.
--
-- `event_type` gains the three catalog fields (C2); `trigger_type.inputSchemaAllowed` is 0057's
-- (spec p3/13 C10). A run records the event that started it (`trigger_event`, unique per
-- flow, so a redelivered event starts no second run, C6) and its chain depth (C10). The consumer
-- reads a tenant's active event flows that name a type through `flow_event_trigger`, with no cache.

ALTER TABLE event_type
    ADD COLUMN triggerable boolean NOT NULL DEFAULT false,
    ADD COLUMN read_permission text CHECK (char_length(read_permission) BETWEEN 1 AND 100),
    ADD COLUMN input_schema jsonb CHECK (input_schema IS NULL OR jsonb_typeof(input_schema) = 'object');

ALTER TABLE flow_run
    ADD COLUMN chain_depth integer NOT NULL DEFAULT 0 CHECK (chain_depth >= 0),
    ADD COLUMN trigger_event text CHECK (char_length(trigger_event) = 36);

CREATE UNIQUE INDEX flow_run_trigger_event ON flow_run (tenant_id, flow_id, trigger_event)
    WHERE trigger_event IS NOT NULL;

CREATE INDEX flow_event_trigger ON flow (tenant_id, (trigger -> 'config' ->> 'event'))
    WHERE active AND trigger ->> 'type' = 'event';
