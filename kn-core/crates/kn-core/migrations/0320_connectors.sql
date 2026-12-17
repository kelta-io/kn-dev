-- Kelta Next core schema 0320 (kn-dev spec p10/16): vendor connectors.
--
-- `connector` is the `connectors` config type (R1): a named set of operations over an outside
-- system, api-backed (an `apis` item) or module-backed (a provider module's `<id>.connector`
-- port), disabled until a writer holding MANAGE_CONNECTORS enables it (R2).
--
-- `connector_request` is the `connector-requests` log (R10): one row per operation call, written
-- by core only, holding the allowlisted exchange (R17) and never a secret, a header or a raw body.
-- `(tenant, connector, operation, idempotency_key)` is unique (R12) and `(tenant, connector,
-- external_reference)` is unique among non-terminal rows (R22), so a message matches one request.
-- `connector_event` is the `connector-events` log (R22): one row per inbound delivery, an orphan
-- when no request matched.
--
-- Three tables no collection maps to: `connector_usage` counts a connector's windows and its
-- vendor pause under the row's lock, every pod sharing it (R31, R33); `connector_token` holds the
-- one sealed OAuth 2.0 access token of a credential (R6); `connector_inbound_audit` coalesces the
-- refused-delivery audit event per connector (R40).

CREATE TABLE connector (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (name ~ '^[a-z][a-z0-9-]{0,39}$'),
    display_name text NOT NULL CHECK (char_length(display_name) BETWEEN 1 AND 100),
    description text CHECK (char_length(description) <= 1000),
    kind text NOT NULL CHECK (kind IN ('api', 'module')),
    api text CHECK (api ~ '^[a-z][a-z0-9-]{0,39}$'),
    module text CHECK (char_length(module) <= 100),
    port text CHECK (char_length(port) <= 150),
    operations jsonb NOT NULL DEFAULT '[]' CHECK (jsonb_typeof(operations) = 'array'),
    operation_settings jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(operation_settings) = 'object'),
    enabled boolean NOT NULL DEFAULT false,
    mode text NOT NULL DEFAULT 'live' CHECK (mode IN ('live', 'double')),
    allowed_callers jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(allowed_callers) = 'object'),
    retry jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(retry) = 'object'),
    limits jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(limits) = 'object'),
    record jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(record) = 'object'),
    inbound jsonb CHECK (jsonb_typeof(inbound) = 'object'),
    callback_timeout_seconds integer CHECK (callback_timeout_seconds >= 1),
    timeout_seconds integer CHECK (timeout_seconds >= 1),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name),
    CONSTRAINT connector_kind_members CHECK (
        (kind = 'api' AND api IS NOT NULL AND module IS NULL AND port IS NULL)
        OR (kind = 'module' AND api IS NULL AND module IS NOT NULL AND port IS NOT NULL))
);

CREATE TABLE connector_request (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    connector text NOT NULL CHECK (connector ~ '^[a-z][a-z0-9-]{0,39}$'),
    operation text NOT NULL CHECK (char_length(operation) BETWEEN 1 AND 100),
    status text NOT NULL CHECK (status IN
        ('QUEUED', 'SENDING', 'PENDING', 'SUCCEEDED', 'FAILED', 'UNKNOWN', 'EXPIRED', 'CANCELLED')),
    idempotency_key text NOT NULL CHECK (idempotency_key ~ '^[A-Za-z0-9_.:-]{1,200}$'),
    input_hash text NOT NULL CHECK (char_length(input_hash) = 64),
    key_reaches_vendor boolean NOT NULL DEFAULT true,
    external_reference text CHECK (char_length(external_reference) <= 500),
    correlation jsonb CHECK (jsonb_typeof(correlation) = 'object'),
    caller_kind text NOT NULL CHECK (caller_kind IN ('flow', 'module', 'system')),
    caller text NOT NULL CHECK (char_length(caller) <= 200),
    mode text NOT NULL DEFAULT 'live' CHECK (mode IN ('live', 'double')),
    attempts integer NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    http_status integer CHECK (http_status BETWEEN 100 AND 599),
    error jsonb CHECK (jsonb_typeof(error) = 'object'),
    request jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(request) = 'object'),
    response jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(response) = 'object'),
    request_bytes integer NOT NULL DEFAULT 0 CHECK (request_bytes >= 0),
    response_bytes integer NOT NULL DEFAULT 0 CHECK (response_bytes >= 0),
    duration_ms integer CHECK (duration_ms >= 0),
    next_attempt_at timestamptz,
    sent_at timestamptz,
    completed_at timestamptz,
    expires_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    CONSTRAINT connector_request_key UNIQUE (tenant_id, connector, operation, idempotency_key)
);
CREATE INDEX connector_request_created ON connector_request (tenant_id, created_at DESC, id DESC);
CREATE INDEX connector_request_status ON connector_request (tenant_id, connector, status, created_at DESC);
CREATE INDEX connector_request_expiry ON connector_request (tenant_id, expires_at) WHERE status IN
    ('SUCCEEDED', 'FAILED', 'EXPIRED', 'CANCELLED');
CREATE INDEX connector_request_correlation ON connector_request (tenant_id, (correlation ->> 'kind'), (correlation ->> 'id'))
    WHERE correlation IS NOT NULL;
-- R22: one non-terminal request per (connector, external reference).
CREATE UNIQUE INDEX connector_request_reference ON connector_request (tenant_id, connector, external_reference)
    WHERE external_reference IS NOT NULL AND status IN ('QUEUED', 'SENDING', 'PENDING', 'UNKNOWN');
CREATE INDEX connector_request_due ON connector_request (tenant_id, next_attempt_at) WHERE next_attempt_at IS NOT NULL;

CREATE TABLE connector_event (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    connector text NOT NULL CHECK (connector ~ '^[a-z][a-z0-9-]{0,39}$'),
    event_id text NOT NULL CHECK (char_length(event_id) BETWEEN 1 AND 500),
    reference text CHECK (char_length(reference) <= 500),
    status_raw text CHECK (char_length(status_raw) <= 500),
    matched boolean NOT NULL DEFAULT false,
    ignored boolean NOT NULL DEFAULT false,
    request_id uuid,
    source text NOT NULL DEFAULT 'vendor' CHECK (source IN ('vendor', 'double', 'module')),
    redacted jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(redacted) = 'object'),
    received_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    CONSTRAINT connector_event_delivery UNIQUE (tenant_id, connector, event_id),
    FOREIGN KEY (tenant_id, request_id) REFERENCES connector_request (tenant_id, id) ON DELETE SET NULL (request_id)
);
CREATE INDEX connector_event_received ON connector_event (tenant_id, received_at DESC, id DESC);
CREATE INDEX connector_event_orphans ON connector_event (tenant_id, connector, reference) WHERE NOT matched;

CREATE TABLE connector_usage (
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    connector text NOT NULL CHECK (connector ~ '^[a-z][a-z0-9-]{0,39}$'),
    minute_started_at timestamptz NOT NULL DEFAULT now(),
    minute_count integer NOT NULL DEFAULT 0 CHECK (minute_count >= 0),
    day_started_at timestamptz NOT NULL DEFAULT now(),
    day_count integer NOT NULL DEFAULT 0 CHECK (day_count >= 0),
    in_flight integer NOT NULL DEFAULT 0 CHECK (in_flight >= 0),
    inbound_started_at timestamptz NOT NULL DEFAULT now(),
    inbound_count integer NOT NULL DEFAULT 0 CHECK (inbound_count >= 0),
    paused_until timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, connector)
);

-- R31, R32: the tenant's own window across every connector.
CREATE TABLE connector_call_budget (
    tenant_id uuid PRIMARY KEY REFERENCES tenant (id) ON DELETE RESTRICT,
    calls integer NOT NULL DEFAULT 0 CHECK (calls >= 0),
    window_started_at timestamptz NOT NULL DEFAULT now(),
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE connector_token (
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    credential_id uuid NOT NULL,
    envelope bytea NOT NULL,
    kid bytea NOT NULL CHECK (octet_length(kid) = 16),
    expires_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, credential_id),
    FOREIGN KEY (tenant_id, credential_id) REFERENCES credential (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX connector_token_kid ON connector_token (kid);

-- R6: a new or cleared secret drops the stored token, so a rotated secret is never answered with
-- a token minted by the old one.
CREATE FUNCTION kn_connector_token_drop() RETURNS trigger LANGUAGE plpgsql
    SET search_path = pg_catalog, public AS $$
BEGIN
 DELETE FROM connector_token WHERE tenant_id = COALESCE(NEW.tenant_id, OLD.tenant_id)
     AND credential_id = COALESCE(NEW.credential_id, OLD.credential_id);
 RETURN COALESCE(NEW, OLD);
END $$;
CREATE TRIGGER credential_secret_drops_token AFTER INSERT OR UPDATE OR DELETE ON credential_secret
    FOR EACH ROW EXECUTE FUNCTION kn_connector_token_drop();

CREATE TABLE connector_inbound_audit (
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    connector text NOT NULL CHECK (connector ~ '^[a-z][a-z0-9-]{0,39}$'),
    window_started_at timestamptz NOT NULL,
    repeats integer NOT NULL DEFAULT 1 CHECK (repeats >= 1),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, connector)
);

DO $$
DECLARE
    name text;
BEGIN
    FOREACH name IN ARRAY ARRAY['connector', 'connector_request', 'connector_event', 'connector_usage',
                                'connector_call_budget', 'connector_token', 'connector_inbound_audit'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', name);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', name);
        EXECUTE format($p$CREATE POLICY tenant_isolation ON %I FOR ALL
            USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
            WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))$p$, name);
    END LOOP;
END $$;
