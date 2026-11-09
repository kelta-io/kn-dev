-- Kelta Next core schema 0051 (spec p3/05): the credentials vault.
--
-- Tenant tables (the forced `tenant_isolation` policy):
-- `credential_type` is the read-only `credential-types` catalog; `credential` the `credentials`
-- config type (the item: name, type, description, active, properties; never a secret);
-- `credential_test` the `credential-tests` log, deleted with its credential.
-- `credential_secret` holds the one sealed secret of a credential (the `KV` envelope and its key
-- id, C4, C5), `credential_state` its last test and last use (C2's computed attributes, outside
-- the item), `credential_test_budget` the tenant's test window (C15). No system collection maps
-- to these three: no generic read path selects them. `credential.credential_type` is the type's
-- key (a text reference, restricted by the reference guard, not a foreign key: ids are uuid).
--
-- Platform tables (RLS enabled and forced, no policy: only a `PlatformTx` reads them, C11):
-- `platform_credential`, `platform_credential_secret`, `platform_credential_state`,
-- `platform_credential_test` and `platform_credential_test_budget` (one row).

CREATE TABLE credential_type (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    key text NOT NULL CHECK (char_length(key) BETWEEN 1 AND 100),
    display_name text NOT NULL,
    description text,
    owner text NOT NULL,
    scopes jsonb NOT NULL CHECK (jsonb_typeof(scopes) = 'array'),
    properties_schema jsonb NOT NULL CHECK (jsonb_typeof(properties_schema) = 'object'),
    secret_schema jsonb NOT NULL CHECK (jsonb_typeof(secret_schema) = 'object'),
    testable boolean NOT NULL DEFAULT false,
    since text,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, key)
);

CREATE TABLE credential (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (name ~ '^[a-z0-9][a-z0-9._-]{0,99}$'),
    display_name text,
    credential_type text NOT NULL,
    description text,
    active boolean NOT NULL DEFAULT true,
    properties jsonb NOT NULL CHECK (jsonb_typeof(properties) = 'object'),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);

CREATE TABLE credential_secret (
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    credential_id uuid NOT NULL,
    envelope bytea NOT NULL,
    kid bytea NOT NULL CHECK (octet_length(kid) = 8),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    PRIMARY KEY (tenant_id, credential_id),
    FOREIGN KEY (tenant_id, credential_id) REFERENCES credential (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX credential_secret_kid ON credential_secret (kid);

CREATE TABLE credential_state (
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    credential_id uuid NOT NULL,
    last_tested_at timestamptz,
    last_test_status text CHECK (last_test_status IN ('PASSED', 'FAILED')),
    last_test_code text,
    last_test_started_at timestamptz,
    last_used_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, credential_id),
    FOREIGN KEY (tenant_id, credential_id) REFERENCES credential (tenant_id, id) ON DELETE CASCADE
);

CREATE TABLE credential_test (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    credential_id uuid NOT NULL,
    status text NOT NULL CHECK (status IN ('PASSED', 'FAILED')),
    code text NOT NULL,
    http_status integer,
    duration_ms integer NOT NULL CHECK (duration_ms >= 0),
    tested_at timestamptz NOT NULL,
    tested_by_id uuid,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, credential_id) REFERENCES credential (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX credential_test_credential ON credential_test (tenant_id, credential_id, tested_at DESC, id DESC);

CREATE TABLE credential_test_budget (
    tenant_id uuid PRIMARY KEY REFERENCES tenant (id) ON DELETE RESTRICT,
    window_started_at timestamptz NOT NULL,
    count integer NOT NULL CHECK (count >= 0),
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE platform_credential (
    id uuid PRIMARY KEY,
    name text NOT NULL UNIQUE CHECK (name ~ '^[a-z0-9][a-z0-9._-]{0,99}$'),
    display_name text,
    credential_type text NOT NULL,
    description text,
    active boolean NOT NULL DEFAULT true,
    properties jsonb NOT NULL CHECK (jsonb_typeof(properties) = 'object'),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid
);

CREATE TABLE platform_credential_secret (
    credential_id uuid PRIMARY KEY REFERENCES platform_credential (id) ON DELETE CASCADE,
    envelope bytea NOT NULL,
    kid bytea NOT NULL CHECK (octet_length(kid) = 8),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL,
    updated_by uuid
);
CREATE INDEX platform_credential_secret_kid ON platform_credential_secret (kid);

CREATE TABLE platform_credential_state (
    credential_id uuid PRIMARY KEY REFERENCES platform_credential (id) ON DELETE CASCADE,
    last_tested_at timestamptz,
    last_test_status text CHECK (last_test_status IN ('PASSED', 'FAILED')),
    last_test_code text,
    last_test_started_at timestamptz,
    last_used_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE platform_credential_test (
    id uuid PRIMARY KEY,
    credential_id uuid NOT NULL REFERENCES platform_credential (id) ON DELETE CASCADE,
    status text NOT NULL CHECK (status IN ('PASSED', 'FAILED')),
    code text NOT NULL,
    http_status integer,
    duration_ms integer NOT NULL CHECK (duration_ms >= 0),
    tested_at timestamptz NOT NULL,
    tested_by_id uuid,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX platform_credential_test_credential ON platform_credential_test (credential_id, tested_at DESC, id DESC);

-- One row: `singleton` is unique and always true. Ids stay application-generated uuids.
CREATE TABLE platform_credential_test_budget (
    id uuid PRIMARY KEY,
    singleton boolean NOT NULL DEFAULT true UNIQUE CHECK (singleton),
    window_started_at timestamptz NOT NULL,
    count integer NOT NULL CHECK (count >= 0),
    created_at timestamptz NOT NULL DEFAULT now()
);

-- Spec p3/05 C19: one coalescing window of capability reads per credential, capability and
-- consumer (spec p2/11). No foreign key: a window outlives its credential's delete, so its
-- closed event is still written.
CREATE TABLE platform_credential_read_window (
    id uuid PRIMARY KEY,
    credential_id uuid NOT NULL,
    credential_name text NOT NULL,
    capability text NOT NULL,
    consumer text NOT NULL,
    opened_at timestamptz NOT NULL,
    ends_at timestamptz NOT NULL,
    first_event_id uuid NOT NULL,
    repeats bigint NOT NULL DEFAULT 0 CHECK (repeats >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (credential_id, capability, consumer)
);
CREATE INDEX platform_credential_read_window_ends ON platform_credential_read_window (ends_at);

DO $$
DECLARE
    name text;
BEGIN
    FOREACH name IN ARRAY ARRAY['credential_type', 'credential', 'credential_secret', 'credential_state',
                                'credential_test', 'credential_test_budget'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', name);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', name);
        EXECUTE format($p$CREATE POLICY tenant_isolation ON %I FOR ALL
            USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
            WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))$p$, name);
    END LOOP;
    FOREACH name IN ARRAY ARRAY['platform_credential', 'platform_credential_secret', 'platform_credential_state',
                                'platform_credential_test', 'platform_credential_test_budget',
                                'platform_credential_read_window'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', name);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', name);
    END LOOP;
END $$;
