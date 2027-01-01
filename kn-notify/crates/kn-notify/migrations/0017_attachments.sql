-- Kn-dev spec p11/05 R20 to R22: the files a mail carries, as [{kind, id, name}]. No byte of one is
-- ever stored here: each is read from its owner right before an attempt, for the mail's own user.
-- They go when the mail is over, as its body does, and the log never serves them.
ALTER TABLE notify.email_message
    ADD COLUMN attachments jsonb CHECK (jsonb_typeof(attachments) = 'array'),
    ADD CONSTRAINT email_message_attachments CHECK (
        attachments IS NULL OR (user_id IS NOT NULL AND status IN ('QUEUED','SENDING')));
