-- Kelta Next core schema 0312 (spec p10/18): the key hierarchy. A KEK (the `local` ring or a KMS)
-- wraps random per-owner, per-purpose DEKs; a DEK seals values. `data_key` is a tenant table (the
-- forced `tenant_isolation` policy, no `org_node_id`); `platform_data_key` is the platform's (RLS
-- enabled and forced, no policy: only a `PlatformTx` reads it). Only `protection::keys` names
-- these tables in Rust (R2).
--
-- One change, no expand/contract (R40): nothing is in production. The version-2 envelopes name a
-- DEK id (16 bytes) where version 1 named a ring key id (8 bytes), so the vault tables' `kid`
-- column holds the DEK id now. A version-1 row is `malformed` on open; the check is added NOT
-- VALID so a development volume that still holds one migrates and is rebuilt.

CREATE TABLE data_key (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    purpose text NOT NULL CHECK (purpose ~ '^[a-z][a-z0-9-]{0,31}$'),
    state text NOT NULL CHECK (state IN ('ACTIVE', 'DECRYPT_ONLY', 'REVOKED', 'DESTROYED')),
    revoked_from text CHECK (revoked_from IN ('ACTIVE', 'DECRYPT_ONLY')),
    provider text NOT NULL CHECK (provider IN ('local', 'kms')),
    kek_ref text NOT NULL CHECK (char_length(kek_ref) BETWEEN 1 AND 512),
    wrapped bytea NOT NULL CHECK (octet_length(wrapped) <= 4096),
    seal_count bigint NOT NULL DEFAULT 0 CHECK (seal_count >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    activated_at timestamptz,
    retired_at timestamptz,
    revoked_at timestamptz,
    destroy_after timestamptz,
    destroyed_at timestamptz,
    CHECK (state <> 'DESTROYED' OR octet_length(wrapped) = 0),
    UNIQUE (tenant_id, id)
);
-- At most one ACTIVE DEK per tenant and purpose (R3).
CREATE UNIQUE INDEX data_key_one_active ON data_key (tenant_id, purpose) WHERE state = 'ACTIVE';
CREATE INDEX data_key_purpose ON data_key (tenant_id, purpose, created_at DESC);

CREATE TABLE platform_data_key (
    id uuid PRIMARY KEY,
    purpose text NOT NULL CHECK (purpose ~ '^[a-z][a-z0-9-]{0,31}$'),
    state text NOT NULL CHECK (state IN ('ACTIVE', 'DECRYPT_ONLY', 'REVOKED', 'DESTROYED')),
    revoked_from text CHECK (revoked_from IN ('ACTIVE', 'DECRYPT_ONLY')),
    provider text NOT NULL CHECK (provider IN ('local', 'kms')),
    kek_ref text NOT NULL CHECK (char_length(kek_ref) BETWEEN 1 AND 512),
    wrapped bytea NOT NULL CHECK (octet_length(wrapped) <= 4096),
    seal_count bigint NOT NULL DEFAULT 0 CHECK (seal_count >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    activated_at timestamptz,
    retired_at timestamptz,
    revoked_at timestamptz,
    destroy_after timestamptz,
    destroyed_at timestamptz,
    CHECK (state <> 'DESTROYED' OR octet_length(wrapped) = 0)
);
CREATE UNIQUE INDEX platform_data_key_one_active ON platform_data_key (purpose) WHERE state = 'ACTIVE';

-- The actions log (R28): never updated or deleted.
CREATE TABLE data_key_action (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    action text NOT NULL CHECK (action IN ('revoke', 'restore', 'rotate', 'destroy', 'rewrap-keys')),
    purpose text,
    status text NOT NULL CHECK (status IN ('DONE', 'FAILED')),
    error_code text,
    detail text,
    keys_changed integer NOT NULL DEFAULT 0 CHECK (keys_changed >= 0),
    actor_id uuid,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id)
);
CREATE INDEX data_key_action_tenant ON data_key_action (tenant_id, created_at DESC, id DESC);

DO $$
DECLARE
    name text;
BEGIN
    FOREACH name IN ARRAY ARRAY['data_key', 'data_key_action'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', name);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', name);
        EXECUTE format($p$CREATE POLICY tenant_isolation ON %I FOR ALL
            USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(),
                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
            WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(),
                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))$p$, name);
    END LOOP;
    EXECUTE 'ALTER TABLE platform_data_key ENABLE ROW LEVEL SECURITY';
    EXECUTE 'ALTER TABLE ONLY platform_data_key FORCE ROW LEVEL SECURITY';
END $$;

-- The log is append-only (R28).
CREATE FUNCTION data_key_action_immutable() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'data_key_action is append-only';
END
$$;
CREATE TRIGGER data_key_action_append_only BEFORE UPDATE OR DELETE ON data_key_action
    FOR EACH ROW EXECUTE FUNCTION data_key_action_immutable();

-- The log is append-only by privilege too: the app role may insert and read it, never change it
-- (R28; the trigger above holds for any other role).
DO $$
BEGIN
    EXECUTE format('REVOKE UPDATE, DELETE, TRUNCATE ON data_key_action FROM %I', session_user);
END $$;

-- The vault's `kid` column names a DEK now (16 bytes).
ALTER TABLE credential_secret DROP CONSTRAINT credential_secret_kid_check;
ALTER TABLE credential_secret ADD CONSTRAINT credential_secret_kid_check CHECK (octet_length(kid) = 16) NOT VALID;
ALTER TABLE platform_credential_secret DROP CONSTRAINT platform_credential_secret_kid_check;
ALTER TABLE platform_credential_secret
    ADD CONSTRAINT platform_credential_secret_kid_check CHECK (octet_length(kid) = 16) NOT VALID;
