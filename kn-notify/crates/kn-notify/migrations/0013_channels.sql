-- Kelta Next notify schema 0013 (kn-dev spec p10/13): notification channels.
--
-- `channel_message` (R43, R45): one delivery of a notification on a channel that has no table of
-- its own (sms, chat, in-app) and every delivery that was not attempted (`SKIPPED`) or refused by a
-- limit (`FAILED` `LIMIT_EXCEEDED`), whatever its channel. Mail stays in `email_message`, push in
-- `push_message`; `delivery_v` is the one log over the three. The rendered parts and the route are
-- in `payload`, cleared at a terminal status like a mail's bodies; the destination is only a mask.
-- `channel_usage` (R49, R50) counts a tenant's channel in a fixed hour and day window, one row each,
-- shared by every pod under the row's lock. `notification_send` (R28, R51) is the idempotency and
-- the cap count of a `notify` call. `destination_verification` (R16) holds a code only as a hash.

CREATE TABLE notify.channel_message (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES public.tenant(id) ON DELETE RESTRICT,
    notification_id uuid NOT NULL,
    channel text NOT NULL CHECK (channel ~ '^[a-z][a-z0-9-]{0,30}$'),
    recipient uuid,
    target text CHECK (char_length(target) <= 100),
    category text NOT NULL CHECK (category ~ '^[a-z][a-z0-9-]{0,40}$'),
    template_key text NOT NULL CHECK (char_length(template_key) BETWEEN 1 AND 100 AND template_key ~ '^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)*$'),
    locale text NOT NULL CHECK (char_length(locale) BETWEEN 2 AND 35 AND locale ~ '^[a-z]{2,3}(-[A-Za-z0-9]{2,8})*$'),
    template_version bigint NOT NULL CHECK (template_version >= 1),
    status text NOT NULL CHECK (status IN ('QUEUED','SENDING','SENT','DELIVERED','FAILED','BOUNCED','SUPPRESSED','SKIPPED')),
    skip_reason text CHECK (skip_reason IN ('PREFERENCE','CHANNEL_DISABLED','NO_DESTINATION','NO_TEMPLATE_PART','NO_PROVIDER','FREQUENCY_CAP')),
    provider text CHECK (char_length(provider) <= 63),
    attempts integer NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    units integer NOT NULL DEFAULT 1 CHECK (units >= 1),
    destination_mask text CHECK (char_length(destination_mask) <= 40),
    payload jsonb CHECK (jsonb_typeof(payload) = 'object' AND octet_length(payload::text) <= 65536),
    next_attempt_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    lease_until timestamptz,
    last_error text CHECK (char_length(last_error) <= 500),
    sent_by uuid,
    record_type text CHECK (char_length(record_type) BETWEEN 1 AND 100),
    record_id uuid,
    org_node_id uuid,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    sent_at timestamptz,
    delivered_at timestamptz,
    UNIQUE (tenant_id,id),
    FOREIGN KEY (tenant_id,recipient) REFERENCES public.platform_user(tenant_id,id) ON DELETE RESTRICT,
    CHECK ((record_type IS NULL) = (record_id IS NULL)),
    CHECK ((recipient IS NULL) <> (target IS NULL)),
    CHECK ((status = 'SENDING') = (lease_until IS NOT NULL)),
    CHECK ((status = 'SKIPPED') = (skip_reason IS NOT NULL)),
    CHECK (status NOT IN ('SENT','DELIVERED','BOUNCED') OR sent_at IS NOT NULL),
    -- R45: a terminal row keeps no content.
    CHECK ((status IN ('SENT','DELIVERED','FAILED','BOUNCED','SUPPRESSED','SKIPPED') AND payload IS NULL)
        OR (status IN ('QUEUED','SENDING') AND payload IS NOT NULL))
);
CREATE INDEX channel_message_log ON notify.channel_message(tenant_id,created_at DESC,id DESC);
CREATE INDEX channel_message_user_day ON notify.channel_message(tenant_id,recipient,channel,created_at) WHERE recipient IS NOT NULL;
CREATE INDEX channel_message_notification ON notify.channel_message(tenant_id,notification_id);
CREATE INDEX channel_message_ended ON notify.channel_message(tenant_id,created_at,id)
    WHERE status IN ('SENT','DELIVERED','FAILED','BOUNCED','SUPPRESSED','SKIPPED');

CREATE TABLE notify.channel_usage (
    tenant_id uuid NOT NULL REFERENCES public.tenant(id) ON DELETE RESTRICT,
    channel text NOT NULL CHECK (channel ~ '^[a-z][a-z0-9-]{0,30}$'),
    span text NOT NULL CHECK (span IN ('hour','day')),
    window_start timestamptz NOT NULL,
    count bigint NOT NULL DEFAULT 0 CHECK (count >= 0),
    cost numeric(20,6) NOT NULL DEFAULT 0 CHECK (cost >= 0),
    PRIMARY KEY (tenant_id,channel,span)
);

CREATE TABLE notify.notification_send (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES public.tenant(id) ON DELETE RESTRICT,
    source text NOT NULL CHECK (source ~ '^[a-z][a-z0-9.-]{0,99}$'),
    idempotency_key text CHECK (char_length(idempotency_key) BETWEEN 1 AND 200),
    answer jsonb,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (tenant_id,id)
);
CREATE UNIQUE INDEX notification_send_key ON notify.notification_send(tenant_id,source,idempotency_key) WHERE idempotency_key IS NOT NULL;
CREATE INDEX notification_send_rate ON notify.notification_send(tenant_id,source,created_at);

CREATE TABLE notify.destination_verification (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES public.tenant(id) ON DELETE RESTRICT,
    user_id uuid NOT NULL,
    destination_id uuid NOT NULL,
    code_hash bytea NOT NULL CHECK (octet_length(code_hash) = 32),
    attempts integer NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    status text NOT NULL DEFAULT 'PENDING' CHECK (status IN ('PENDING','VERIFIED','FAILED','EXPIRED')),
    expires_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (tenant_id,id),
    FOREIGN KEY (tenant_id,user_id) REFERENCES public.platform_user(tenant_id,id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id,destination_id) REFERENCES public.notification_destination(tenant_id,id) ON DELETE CASCADE
);
CREATE INDEX destination_verification_user ON notify.destination_verification(tenant_id,user_id,created_at);

DO $$
DECLARE t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['channel_message','notification_send','destination_verification'] LOOP
        EXECUTE format('ALTER TABLE notify.%I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE ONLY notify.%I FORCE ROW LEVEL SECURITY', t);
        EXECUTE format($p$CREATE POLICY tenant_isolation ON notify.%I FOR ALL
            USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
            WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))$p$, t);
    END LOOP;
    EXECUTE $p$ALTER TABLE notify.channel_usage ENABLE ROW LEVEL SECURITY$p$;
    EXECUTE $p$ALTER TABLE ONLY notify.channel_usage FORCE ROW LEVEL SECURITY$p$;
    EXECUTE $p$CREATE POLICY tenant_isolation ON notify.channel_usage FOR ALL
        USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
        WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))$p$;
END $$;

-- R43: a mail and a push say which user, notification and category they are for, so the one log
-- links them; a push may also name the inbox row a tap marks read (R35) and a collapse key (R42).
ALTER TABLE notify.email_message ADD COLUMN user_id uuid;
ALTER TABLE notify.email_message ADD COLUMN notification_id uuid;
ALTER TABLE notify.email_message ADD COLUMN category text CHECK (category ~ '^[a-z][a-z0-9-]{0,40}$');
CREATE INDEX email_message_notification ON notify.email_message(tenant_id,notification_id) WHERE notification_id IS NOT NULL;
ALTER TABLE notify.push_message ADD COLUMN notification_id uuid;
ALTER TABLE notify.push_message ADD COLUMN category text CHECK (category ~ '^[a-z][a-z0-9-]{0,40}$');
ALTER TABLE notify.push_message ADD COLUMN inbox_id uuid;
ALTER TABLE notify.push_message ADD COLUMN collapse_key text CHECK (collapse_key ~ '^[A-Za-z0-9_.:-]{1,100}$');
ALTER TABLE notify.push_message ADD COLUMN channels jsonb CHECK (jsonb_typeof(channels) = 'object');
CREATE INDEX push_message_notification ON notify.push_message(tenant_id,notification_id) WHERE notification_id IS NOT NULL;
-- R17, R23: the frequency cap counts a user's rows in the rolling day.
CREATE INDEX push_message_user_day ON notify.push_message(tenant_id,recipient,created_at);

-- R39: `android` joins `apple`; the token and the app id are checked per platform, and FCM has
-- no sandbox.
ALTER TABLE notify.push_device DROP CONSTRAINT push_device_platform_check;
ALTER TABLE notify.push_device ADD CONSTRAINT push_device_platform_check CHECK (platform IN ('apple','android'));
ALTER TABLE notify.push_device DROP CONSTRAINT push_device_token_check;
ALTER TABLE notify.push_device ADD CONSTRAINT push_device_token_check CHECK (
    (platform = 'apple' AND token ~ '^[0-9a-f]{64,200}$')
    OR (platform = 'android' AND token ~ '^[A-Za-z0-9_:-]{20,4096}$' AND environment = 'production'));
ALTER TABLE notify.push_device DROP CONSTRAINT push_device_app_id_check;
ALTER TABLE notify.push_device ADD CONSTRAINT push_device_app_id_check CHECK (
    char_length(app_id) BETWEEN 12 AND 255 AND (
        (platform = 'apple' AND app_id ~ '^[A-Z0-9]{10}\.[A-Za-z0-9.-]+$')
        OR (platform = 'android' AND app_id ~ '^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+$')));

-- R43: one log across the three tables. `security_invoker` keeps each table's tenant policy: the
-- view reads as the caller. Rendered parts, variables, addresses and tokens are not columns.
CREATE VIEW notify.delivery_v WITH (security_invoker = true) AS
    SELECT e.id, e.tenant_id, 'email'::text AS channel, e.status, NULL::text AS skip_reason,
           'smtp'::text AS provider, e.category, e.template_key, e.locale, e.attempts, e.last_error,
           e.created_at, e.sent_at, NULL::timestamptz AS delivered_at, e.user_id AS recipient, e.notification_id
      FROM notify.email_message e
    UNION ALL
    SELECT p.id, p.tenant_id, 'push'::text, p.status, NULL::text,
           'push'::text, p.category, p.template_key, p.locale, p.attempts, p.last_error,
           p.created_at, p.sent_at, NULL::timestamptz, p.recipient, p.notification_id
      FROM notify.push_message p
    UNION ALL
    SELECT c.id, c.tenant_id, c.channel, c.status, c.skip_reason,
           c.provider, c.category, c.template_key, c.locale, c.attempts, c.last_error,
           c.created_at, c.sent_at, c.delivered_at, c.recipient, c.notification_id
      FROM notify.channel_message c;
