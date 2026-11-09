-- The email log's retention type (kn-dev spec p3/04 C14) selects ended rows oldest first through
-- this index; queued and sending rows are delivery work and never match it.
CREATE INDEX email_message_ended ON notify.email_message(tenant_id,created_at,id) WHERE status IN ('SENT','FAILED');
