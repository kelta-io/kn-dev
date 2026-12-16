-- Kelta Next core schema 0370 (kn-dev spec p10/13): notification channels.
--
-- Three catalog and config tables, read by kn-notify and edited as every config type:
-- `notification_channel` (R1, the platform's catalog, seeded by kn-notify's package),
-- `channel_provider` (R2) and `notification_category` (R18). Three tables of a person's own data,
-- `treeScope: root-write` with the personal column (every binding reads; a binding below the root
-- writes only rows whose personal column is set, and a root binding, kn-notify's, writes them
-- all): `notification_destination` (R14), `notification_preference` (R19) and `notification` (R31,
-- the in-app inbox). `message_template` gains `channels` and `category` (R9, R13).

CREATE TABLE notification_channel (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    key text NOT NULL CHECK (key ~ '^[a-z][a-z0-9-]{0,30}$'),
    display_name text NOT NULL CHECK (char_length(display_name) BETWEEN 1 AND 100),
    addressing text NOT NULL CHECK (addressing IN ('user', 'target')),
    parts jsonb NOT NULL DEFAULT '[]' CHECK (jsonb_typeof(parts) = 'array'),
    quiet_hours boolean NOT NULL DEFAULT false,
    default_enabled boolean NOT NULL DEFAULT true,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, key)
);

CREATE TABLE notification_category (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    key text NOT NULL CHECK (key ~ '^[a-z][a-z0-9-]{0,40}$'),
    display_name text NOT NULL CHECK (char_length(display_name) BETWEEN 1 AND 100),
    description text CHECK (char_length(description) <= 1000),
    mandatory boolean NOT NULL DEFAULT false,
    defaults jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(defaults) = 'object'),
    urgent boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, key)
);

CREATE TABLE channel_provider (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (name ~ '^[a-z0-9][a-z0-9-]{0,62}$'),
    channel text NOT NULL CHECK (channel ~ '^[a-z][a-z0-9-]{0,30}$'),
    kind text NOT NULL CHECK (kind IN ('native', 'connector')),
    native text CHECK (native IN ('smtp', 'apns', 'fcm', 'inbox')),
    connector text CHECK (connector ~ '^[a-z][a-z0-9-]{0,39}$'),
    operation text CHECK (char_length(operation) <= 100),
    mapping jsonb CHECK (jsonb_typeof(mapping) = 'object'),
    priority integer NOT NULL DEFAULT 100 CHECK (priority BETWEEN 0 AND 1000),
    enabled boolean NOT NULL DEFAULT true,
    unit_cost text NOT NULL DEFAULT '0' CHECK (unit_cost ~ '^[0-9]{1,7}(\.[0-9]{1,6})?$'),
    max_per_minute integer CHECK (max_per_minute BETWEEN 1 AND 100000),
    targets jsonb CHECK (jsonb_typeof(targets) = 'object'),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name),
    CONSTRAINT channel_provider_kind_members CHECK (
        (kind = 'native' AND native IS NOT NULL AND connector IS NULL AND operation IS NULL AND mapping IS NULL)
        OR (kind = 'connector' AND native IS NULL AND connector IS NOT NULL AND operation IS NOT NULL))
);
CREATE INDEX channel_provider_channel ON channel_provider (tenant_id, channel, priority, name);

CREATE TABLE notification_destination (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    user_id uuid NOT NULL,
    channel text NOT NULL CHECK (channel IN ('sms')),
    address text NOT NULL CHECK (address ~ '^\+[1-9][0-9]{6,14}$'),
    verified_at timestamptz,
    "primary" boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, user_id) REFERENCES platform_user (tenant_id, id) ON DELETE CASCADE
);
CREATE UNIQUE INDEX notification_destination_address ON notification_destination (tenant_id, user_id, channel, address);
-- R14: at most one primary per user and channel.
CREATE UNIQUE INDEX notification_destination_primary ON notification_destination (tenant_id, user_id, channel) WHERE "primary";

CREATE TABLE notification_preference (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    user_id uuid NOT NULL,
    event text NOT NULL CHECK (char_length(event) BETWEEN 1 AND 100),
    channel text NOT NULL CHECK (channel ~ '^([a-z][a-z0-9-]{0,30}|\*)$'),
    enabled boolean NOT NULL DEFAULT true,
    "window" jsonb CHECK (jsonb_typeof("window") = 'object'),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, user_id) REFERENCES platform_user (tenant_id, id) ON DELETE CASCADE,
    CONSTRAINT notification_preference_quiet CHECK ((event = 'quiet-hours') = ("window" IS NOT NULL))
);
-- R19: unique on (user, event, channel).
CREATE UNIQUE INDEX notification_preference_key ON notification_preference (tenant_id, user_id, event, channel);

CREATE TABLE notification (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    recipient_id uuid NOT NULL,
    title text NOT NULL CHECK (char_length(title) <= 200),
    body text NOT NULL CHECK (char_length(body) <= 4096),
    route text CHECK (char_length(route) <= 200),
    params jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(params) = 'object'),
    category text CHECK (char_length(category) <= 41),
    template_key text CHECK (char_length(template_key) <= 100),
    collapse_key text CHECK (collapse_key ~ '^[A-Za-z0-9_.:-]{1,100}$'),
    delivery_id text CHECK (char_length(delivery_id) <= 36),
    read_at timestamptz,
    archived_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, recipient_id) REFERENCES platform_user (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX notification_inbox ON notification (tenant_id, recipient_id, created_at DESC, id DESC);
CREATE INDEX notification_unread ON notification (tenant_id, recipient_id) WHERE read_at IS NULL;
-- R36: one unread row per recipient and collapse key.
CREATE UNIQUE INDEX notification_collapse ON notification (tenant_id, recipient_id, collapse_key)
    WHERE collapse_key IS NOT NULL AND read_at IS NULL;
-- R26, R55: a redelivered work item writes one row.
CREATE UNIQUE INDEX notification_delivery ON notification (tenant_id, delivery_id) WHERE delivery_id IS NOT NULL;

ALTER TABLE message_template ADD COLUMN channels jsonb CHECK (jsonb_typeof(channels) = 'object');
-- R13: null is the derived category (`account` when transactional, else `activity`), so the
-- transactional flag and the category cannot disagree on a row nobody classified.
ALTER TABLE message_template ADD COLUMN category text CHECK (category ~ '^[a-z][a-z0-9-]{0,40}$');

DO $$
DECLARE t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['notification_channel', 'notification_category', 'channel_provider',
                             'notification_destination', 'notification_preference', 'notification'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', t);
        EXECUTE format($p$CREATE POLICY tenant_isolation ON %I FOR ALL
            USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
            WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))$p$, t);
    END LOOP;
    -- The root-write set (spec p9/05 R26) of the three personal tables: a binding below the root
    -- writes only rows whose personal column is set.
    FOR t IN SELECT unnest(ARRAY['notification_destination:user_id', 'notification_preference:user_id', 'notification:recipient_id']) LOOP
        EXECUTE format('CREATE POLICY org_root_write_insert ON %I AS RESTRICTIVE FOR INSERT TO SESSION_USER WITH CHECK ((%I IS NOT NULL))',
            split_part(t, ':', 1), split_part(t, ':', 2));
        EXECUTE format('CREATE POLICY org_root_write_update ON %I AS RESTRICTIVE FOR UPDATE TO SESSION_USER USING ((%I IS NOT NULL)) WITH CHECK ((%I IS NOT NULL))',
            split_part(t, ':', 1), split_part(t, ':', 2), split_part(t, ':', 2));
        EXECUTE format('CREATE POLICY org_root_write_delete ON %I AS RESTRICTIVE FOR DELETE TO SESSION_USER USING ((%I IS NOT NULL))',
            split_part(t, ':', 1), split_part(t, ':', 2));
    END LOOP;
    -- The catalog and the two config tables: root writes only (the default `root` scope).
END
$$;
