-- Operational mail content never appears in a generic Core collection.
CREATE SCHEMA notify;
DO $$ BEGIN EXECUTE format('GRANT USAGE ON SCHEMA notify TO %I', session_user); END $$;

CREATE TABLE notify.email_message (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES public.tenant(id) ON DELETE RESTRICT,
    recipient text NOT NULL CHECK (char_length(recipient) BETWEEN 1 AND 254 AND recipient !~ E'[\\r\\n]'),
    template_key text NOT NULL CHECK (char_length(template_key) BETWEEN 1 AND 100 AND template_key ~ '^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)*$'),
    locale text NOT NULL CHECK (char_length(locale) BETWEEN 2 AND 35 AND locale ~ '^[a-z]{2,3}(-[A-Za-z0-9]{2,8})*$'),
    template_version bigint NOT NULL CHECK (template_version >= 1),
    subject text NOT NULL CHECK (subject !~ E'[\\r\\n]' AND octet_length(subject) <= 10485760),
    body_html bytea CHECK (body_html IS NULL OR octet_length(body_html) <= 10485760),
    body_text bytea CHECK (body_text IS NULL OR octet_length(body_text) <= 10485760),
    status text NOT NULL DEFAULT 'QUEUED' CHECK (status IN ('QUEUED','SENDING','SENT','FAILED')),
    attempts integer NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    next_attempt_at timestamptz NOT NULL DEFAULT now(),
    lease_until timestamptz,
    last_error text CHECK (char_length(last_error) <= 500),
    source text NOT NULL CHECK (char_length(source) BETWEEN 1 AND 100 AND source ~ '^[a-z][a-z0-9.-]*$'),
    idempotency_key text CHECK (char_length(idempotency_key) BETWEEN 1 AND 200),
    record_type text CHECK (char_length(record_type) BETWEEN 1 AND 100),
    record_id uuid,
    sent_by uuid,
    relay_message_id text,
    created_at timestamptz NOT NULL DEFAULT now(),
    sent_at timestamptz,
    UNIQUE (tenant_id,id),
    UNIQUE (tenant_id,source,idempotency_key),
    FOREIGN KEY (tenant_id,sent_by) REFERENCES public.platform_user(tenant_id,id) ON DELETE RESTRICT,
    CHECK ((record_type IS NULL) = (record_id IS NULL)),
    CHECK ((status = 'SENDING') = (lease_until IS NOT NULL)),
    CHECK ((status = 'SENT') = (sent_at IS NOT NULL)),
    CHECK ((status IN ('SENT','FAILED') AND body_html IS NULL AND body_text IS NULL)
        OR (status IN ('QUEUED','SENDING') AND body_html IS NOT NULL))
);
CREATE INDEX email_message_log ON notify.email_message(tenant_id,created_at DESC,id DESC);
CREATE INDEX email_message_api_rate ON notify.email_message(tenant_id,created_at) WHERE source = 'api';
ALTER TABLE notify.email_message ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY notify.email_message FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON notify.email_message FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),NULLIF(current_setting('app.current_tenant_id',true),'')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),NULLIF(current_setting('app.current_tenant_id',true),'')::uuid));
