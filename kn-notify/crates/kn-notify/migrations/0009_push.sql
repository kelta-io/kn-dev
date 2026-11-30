-- Push notifications (kn-dev spec p8/02 R52, R53): a user's registered devices and the pushes
-- queued for a user. A push's title and body are the template's rendered subject and text; they
-- are cleared at a terminal status, like a mail's parts. No device token is ever served.
CREATE TABLE notify.push_device (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES public.tenant(id) ON DELETE RESTRICT,
    user_id uuid NOT NULL,
    platform text NOT NULL CHECK (platform IN ('apple')),
    token text NOT NULL CHECK (token ~ '^[0-9a-f]{64,200}$'),
    environment text NOT NULL CHECK (environment IN ('production','sandbox')),
    app_id text NOT NULL CHECK (char_length(app_id) BETWEEN 12 AND 255 AND app_id ~ '^[A-Z0-9]{10}\.[A-Za-z0-9.-]+$'),
    locale text NOT NULL CHECK (char_length(locale) BETWEEN 2 AND 35 AND locale ~ '^[a-z]{2,3}(-[A-Za-z0-9]{2,8})*$'),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    updated_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (tenant_id,id),
    UNIQUE (tenant_id,app_id,token),
    FOREIGN KEY (tenant_id,user_id) REFERENCES public.platform_user(tenant_id,id) ON DELETE RESTRICT
);
CREATE INDEX push_device_user ON notify.push_device(tenant_id,user_id,created_at,id);
ALTER TABLE notify.push_device ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY notify.push_device FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON notify.push_device FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),NULLIF(current_setting('app.current_tenant_id',true),'')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),NULLIF(current_setting('app.current_tenant_id',true),'')::uuid));

CREATE TABLE notify.push_message (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES public.tenant(id) ON DELETE RESTRICT,
    recipient uuid NOT NULL,
    sent_by uuid,
    template_key text NOT NULL CHECK (char_length(template_key) BETWEEN 1 AND 100 AND template_key ~ '^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)*$'),
    locale text NOT NULL CHECK (char_length(locale) BETWEEN 2 AND 35 AND locale ~ '^[a-z]{2,3}(-[A-Za-z0-9]{2,8})*$'),
    template_version bigint NOT NULL CHECK (template_version >= 1),
    title text CHECK (octet_length(title) <= 4096),
    body text CHECK (octet_length(body) <= 4096),
    route text NOT NULL CHECK (char_length(route) BETWEEN 1 AND 200 AND route ~ '^[a-z][a-z0-9-]*(\.[a-z0-9][a-z0-9-]*)*$'),
    params jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(params) = 'object'),
    status text NOT NULL DEFAULT 'QUEUED' CHECK (status IN ('QUEUED','SENDING','SENT','FAILED')),
    attempts integer NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    delivered integer NOT NULL DEFAULT 0 CHECK (delivered >= 0),
    next_attempt_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    lease_until timestamptz,
    last_error text CHECK (char_length(last_error) <= 500),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    sent_at timestamptz,
    UNIQUE (tenant_id,id),
    FOREIGN KEY (tenant_id,recipient) REFERENCES public.platform_user(tenant_id,id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id,sent_by) REFERENCES public.platform_user(tenant_id,id) ON DELETE RESTRICT,
    CHECK ((status = 'SENDING') = (lease_until IS NOT NULL)),
    CHECK ((status = 'SENT') = (sent_at IS NOT NULL)),
    CHECK ((status IN ('SENT','FAILED') AND title IS NULL AND body IS NULL)
        OR (status IN ('QUEUED','SENDING') AND title IS NOT NULL AND body IS NOT NULL))
);
CREATE INDEX push_message_log ON notify.push_message(tenant_id,created_at DESC,id DESC);
ALTER TABLE notify.push_message ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY notify.push_message FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON notify.push_message FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),NULLIF(current_setting('app.current_tenant_id',true),'')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),NULLIF(current_setting('app.current_tenant_id',true),'')::uuid));
