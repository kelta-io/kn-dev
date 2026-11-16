-- Flow mail (kn-dev spec p3/10 C12, C13): the flow run whose email step queued a message, the
-- log's `filter[flowRun]`, and the rolling-hour count of the tenant's flow mail. No foreign key:
-- `flow-runs` is core's table and its retention (spec p3/04) deletes runs a message outlives.
ALTER TABLE notify.email_message ADD COLUMN flow_run_id uuid;
ALTER TABLE notify.email_message ADD CONSTRAINT email_message_flow_run CHECK (flow_run_id IS NULL OR source = 'flow');
CREATE INDEX email_message_flow_run ON notify.email_message(tenant_id,flow_run_id) WHERE flow_run_id IS NOT NULL;
CREATE INDEX email_message_flow_rate ON notify.email_message(tenant_id,created_at) WHERE source = 'flow';
