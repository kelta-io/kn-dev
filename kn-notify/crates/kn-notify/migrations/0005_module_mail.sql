-- Module mail through the port kn-notify.send (kn-dev spec p4/07 C22): a message a module that is
-- not a system module queued has `source` `module` and its module id in `module`; the log's
-- `filter[module]`; the rolling-hour count of the tenant's module mail; and the port's dedupe on
-- (tenant, Idempotency-Key), whatever the source.
ALTER TABLE notify.email_message ADD COLUMN module text;
ALTER TABLE notify.email_message ADD CONSTRAINT email_message_module CHECK (
    (source = 'module') = (module IS NOT NULL)
    AND (module IS NULL OR (char_length(module) BETWEEN 2 AND 63 AND module ~ '^[a-z][a-z0-9-]*$'))
);
CREATE INDEX email_message_module ON notify.email_message(tenant_id,module) WHERE module IS NOT NULL;
CREATE INDEX email_message_module_rate ON notify.email_message(tenant_id,created_at) WHERE source = 'module';
CREATE INDEX email_message_call ON notify.email_message(tenant_id,idempotency_key) WHERE idempotency_key IS NOT NULL;
