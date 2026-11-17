-- The relay of a message's last attempt (kn-dev spec p5/12 C9): `platform` (`notify.smtp.*`) or
-- `tenant` (the tenant's own `notify.relay.*`); NULL before the first attempt ends. No host is
-- stored. The email log serves it as `relay` with `filter[relay]`.
ALTER TABLE notify.email_message ADD COLUMN relay text;
ALTER TABLE notify.email_message ADD CONSTRAINT email_message_relay CHECK (relay IN ('platform', 'tenant'));
CREATE INDEX email_message_relay ON notify.email_message(tenant_id,relay) WHERE relay IS NOT NULL;
