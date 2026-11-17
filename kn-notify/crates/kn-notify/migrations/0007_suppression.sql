-- Suppressed mail (kn-dev spec p5/13 C3, C4): a send to a suppressed address is stored as
-- `SUPPRESSED`, terminal, with no body and no delivery work; `suppression_reason` is the
-- reason that stopped it. `bulk` is the rendered variant's `transactional: false` (C2), read by
-- delivery for the unsubscribe headers (C6).
ALTER TABLE notify.email_message DROP CONSTRAINT email_message_status_check;
ALTER TABLE notify.email_message ADD CONSTRAINT email_message_status_check
    CHECK (status IN ('QUEUED','SENDING','SENT','FAILED','SUPPRESSED'));
DO $$
DECLARE
    body_check text;
BEGIN
    SELECT conname INTO STRICT body_check FROM pg_constraint
     WHERE conrelid = 'notify.email_message'::regclass AND contype = 'c'
       AND pg_get_constraintdef(oid) LIKE '%body_html IS NOT NULL%';
    EXECUTE format('ALTER TABLE notify.email_message DROP CONSTRAINT %I', body_check);
END $$;
ALTER TABLE notify.email_message ADD CONSTRAINT email_message_body
    CHECK ((status IN ('SENT','FAILED','SUPPRESSED') AND body_html IS NULL AND body_text IS NULL)
        OR (status IN ('QUEUED','SENDING') AND body_html IS NOT NULL));
ALTER TABLE notify.email_message ADD COLUMN suppression_reason text;
ALTER TABLE notify.email_message ADD CONSTRAINT email_message_suppression_reason
    CHECK ((status = 'SUPPRESSED') = (suppression_reason IS NOT NULL)
        AND suppression_reason IN ('UNSUBSCRIBE','BOUNCE','COMPLAINT','MANUAL'));
ALTER TABLE notify.email_message ADD COLUMN bulk boolean NOT NULL DEFAULT false;
-- Retention ends suppressed rows like sent and failed ones (spec p3/04 C14).
DROP INDEX notify.email_message_ended;
CREATE INDEX email_message_ended ON notify.email_message(tenant_id,created_at,id)
    WHERE status IN ('SENT','FAILED','SUPPRESSED');
