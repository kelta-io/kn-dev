-- Kn-dev spec p11/06 R11, R14, R17 to R20, R25: what a delivery of a report needs of the log.
--
-- * `email_message.stop_schedule_id`: the schedule the mail's own stop link ends, for its recipient
--   alone. The link is minted for each attempt and never stored.
-- * `unlisted`: that the message was sent would tell something about its recipient's records, so
--   neither admin log has the row. Everything else treats it as any other.
-- * `notification_send.purpose`: whose hourly budget counts the call, when not its source's.
--   `module`: which module made it, so a caller reads the states of its own calls alone.
ALTER TABLE notify.email_message
    ADD COLUMN stop_schedule_id uuid,
    ADD COLUMN unlisted boolean NOT NULL DEFAULT false,
    -- A mail to an address of nobody here carries files too; each file's owner decides who it is for.
    DROP CONSTRAINT email_message_attachments,
    ADD CONSTRAINT email_message_attachments CHECK (
        attachments IS NULL OR status IN ('QUEUED','SENDING'));
ALTER TABLE notify.push_message ADD COLUMN unlisted boolean NOT NULL DEFAULT false;
-- A mail to an address that was skipped or over a cap names neither a user nor a target.
ALTER TABLE notify.channel_message
    ADD COLUMN unlisted boolean NOT NULL DEFAULT false,
    DROP CONSTRAINT channel_message_check1,
    ADD CONSTRAINT channel_message_addressee CHECK (
        (recipient IS NULL) <> (target IS NULL)
        OR (recipient IS NULL AND target IS NULL AND channel = 'email'));

ALTER TABLE notify.notification_send
    ADD COLUMN purpose text CHECK (purpose = 'report-delivery'),
    ADD COLUMN module text CHECK (char_length(module) BETWEEN 1 AND 100);
CREATE INDEX notification_send_purpose ON notify.notification_send(tenant_id,purpose,created_at)
    WHERE purpose IS NOT NULL;

CREATE OR REPLACE VIEW notify.delivery_v WITH (security_invoker = true) AS
    SELECT e.id, e.tenant_id, 'email'::text AS channel, e.status, NULL::text AS skip_reason,
           'smtp'::text AS provider, e.category, e.template_key, e.locale, e.attempts, e.last_error,
           e.created_at, e.sent_at, NULL::timestamptz AS delivered_at, e.user_id AS recipient, e.notification_id,
           e.unlisted
      FROM notify.email_message e
    UNION ALL
    SELECT p.id, p.tenant_id, 'push'::text, p.status, NULL::text,
           'push'::text, p.category, p.template_key, p.locale, p.attempts, p.last_error,
           p.created_at, p.sent_at, NULL::timestamptz, p.recipient, p.notification_id,
           p.unlisted
      FROM notify.push_message p
    UNION ALL
    SELECT c.id, c.tenant_id, c.channel, c.status, c.skip_reason,
           c.provider, c.category, c.template_key, c.locale, c.attempts, c.last_error,
           c.created_at, c.sent_at, c.delivered_at, c.recipient, c.notification_id,
           c.unlisted
      FROM notify.channel_message c;
