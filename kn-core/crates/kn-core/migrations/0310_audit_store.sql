-- Kelta Next core schema 0310 (kn-dev spec p10/19): the tamper-evident audit store.
--
-- 1. The audit row gains its actor kind, its install's module and kind, its retention class, the
--    leaf hash and salt and the commitments of its personal members (R22), the redaction list
--    (R41) and the block it was sealed into (R25). A row that existed before this migration gets a
--    legacy leaf, which a verifier does not recompute.
-- 2. Blocks, per chain (tenant and retention class, or the platform's class), the anchor
--    retention leaves (R29), the signing keys (R27), the verification and export resources (R34,
--    R36) and the touch read windows (R12).
-- 3. Append-only by privilege (R28): the app role (and `kn_org_root`, which mirrors it) holds SELECT
--    and INSERT on the audit tables and UPDATE only on `block_no` and `block_pos`, never DELETE or
--    TRUNCATE. Retention and redaction are the SECURITY DEFINER functions below, owned by this
--    migration's role (the table owner). A PlatformTx runs as that owner, so on the platform's own
--    tables the protection against the application is the RLS that gives the app role no row, and
--    the privilege applies to the roles that reach them as tenant transactions.

ALTER TABLE audit_event
    ADD COLUMN actor_kind text,
    ADD COLUMN actor_via_module text,
    ADD COLUMN actor_via_kind text,
    ADD COLUMN retention_class text,
    ADD COLUMN leaf bytea,
    ADD COLUMN salt bytea,
    ADD COLUMN commitments jsonb,
    ADD COLUMN redacted text[] NOT NULL DEFAULT '{}',
    ADD COLUMN block_no bigint,
    ADD COLUMN block_pos integer,
    ADD COLUMN legacy_leaf boolean NOT NULL DEFAULT false;
UPDATE audit_event SET
    actor_kind = CASE WHEN actor_type = 'user' AND actor_via_id IS NOT NULL THEN 'delegated'
                      WHEN actor_type = 'user' THEN 'person' ELSE actor_type END,
    retention_class = 'default',
    leaf = sha256(convert_to('kn-audit-legacy-v1', 'UTF8') || uuid_send(id)),
    salt = '\x00000000000000000000000000000000'::bytea,
    commitments = '{}'::jsonb,
    legacy_leaf = true;
ALTER TABLE audit_event
    ALTER COLUMN actor_kind SET NOT NULL,
    ALTER COLUMN retention_class SET NOT NULL,
    ALTER COLUMN leaf SET NOT NULL,
    ALTER COLUMN salt SET NOT NULL,
    ALTER COLUMN commitments SET NOT NULL,
    ADD CONSTRAINT audit_event_leaf_len CHECK (octet_length(leaf) = 32),
    ADD CONSTRAINT audit_event_salt_len CHECK (octet_length(salt) = 16),
    ADD CONSTRAINT audit_event_sealed_both CHECK ((block_no IS NULL) = (block_pos IS NULL));
CREATE INDEX audit_event_unsealed ON audit_event (tenant_id, retention_class, created_at, id) WHERE block_no IS NULL;
CREATE INDEX audit_event_block ON audit_event (tenant_id, retention_class, block_no, block_pos) WHERE block_no IS NOT NULL;
CREATE INDEX audit_event_tenant_actor_kind ON audit_event (tenant_id, actor_kind, occurred_at DESC, id DESC);
CREATE INDEX audit_event_tenant_target ON audit_event (tenant_id, target_type, target_id, occurred_at DESC, id DESC);

ALTER TABLE platform_audit_event
    ADD COLUMN actor_kind text,
    ADD COLUMN actor_via_module text,
    ADD COLUMN actor_via_kind text,
    ADD COLUMN retention_class text,
    ADD COLUMN leaf bytea,
    ADD COLUMN salt bytea,
    ADD COLUMN commitments jsonb,
    ADD COLUMN redacted text[] NOT NULL DEFAULT '{}',
    ADD COLUMN block_no bigint,
    ADD COLUMN block_pos integer,
    ADD COLUMN legacy_leaf boolean NOT NULL DEFAULT false;
UPDATE platform_audit_event SET
    actor_kind = CASE WHEN actor_type = 'user' THEN 'person' ELSE actor_type END,
    retention_class = 'default',
    leaf = sha256(convert_to('kn-audit-legacy-v1', 'UTF8') || uuid_send(id)),
    salt = '\x00000000000000000000000000000000'::bytea,
    commitments = '{}'::jsonb,
    legacy_leaf = true;
ALTER TABLE platform_audit_event
    ALTER COLUMN actor_kind SET NOT NULL,
    ALTER COLUMN retention_class SET NOT NULL,
    ALTER COLUMN leaf SET NOT NULL,
    ALTER COLUMN salt SET NOT NULL,
    ALTER COLUMN commitments SET NOT NULL,
    ADD CONSTRAINT platform_audit_event_leaf_len CHECK (octet_length(leaf) = 32),
    ADD CONSTRAINT platform_audit_event_salt_len CHECK (octet_length(salt) = 16),
    ADD CONSTRAINT platform_audit_event_sealed_both CHECK ((block_no IS NULL) = (block_pos IS NULL));
CREATE INDEX platform_audit_event_unsealed ON platform_audit_event (retention_class, created_at, id) WHERE block_no IS NULL;
CREATE INDEX platform_audit_event_block ON platform_audit_event (retention_class, block_no, block_pos) WHERE block_no IS NOT NULL;

-- A block: one signed Merkle tree of a chain's leaves (R25).
CREATE TABLE audit_block (
    id uuid NOT NULL,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    class text NOT NULL CHECK (class ~ '^[a-z][a-z0-9-]{0,31}$'),
    block_no bigint NOT NULL CHECK (block_no >= 1),
    prev_hash bytea NOT NULL CHECK (octet_length(prev_hash) = 32),
    leaf_count integer NOT NULL CHECK (leaf_count >= 1),
    root bytea NOT NULL CHECK (octet_length(root) = 32),
    sealed_at timestamptz NOT NULL,
    signer_kid text NOT NULL,
    block_hash bytea NOT NULL CHECK (octet_length(block_hash) = 32),
    signature bytea NOT NULL CHECK (octet_length(signature) = 64),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, class, block_no)
);
CREATE TABLE platform_audit_block (
    id uuid PRIMARY KEY,
    class text NOT NULL CHECK (class ~ '^[a-z][a-z0-9-]{0,31}$'),
    block_no bigint NOT NULL CHECK (block_no >= 1),
    prev_hash bytea NOT NULL CHECK (octet_length(prev_hash) = 32),
    leaf_count integer NOT NULL CHECK (leaf_count >= 1),
    root bytea NOT NULL CHECK (octet_length(root) = 32),
    sealed_at timestamptz NOT NULL,
    signer_kid text NOT NULL,
    block_hash bytea NOT NULL CHECK (octet_length(block_hash) = 32),
    signature bytea NOT NULL CHECK (octet_length(signature) = 64),
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (class, block_no)
);

-- What retention leaves of the blocks it deleted (R29): one row per chain, replaced in place by
-- `audit_retention_delete` alone.
CREATE TABLE audit_chain_anchor (
    id uuid NOT NULL,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    class text NOT NULL,
    through_block_no bigint NOT NULL CHECK (through_block_no >= 1),
    through_block_hash bytea NOT NULL CHECK (octet_length(through_block_hash) = 32),
    deleted_rows bigint NOT NULL CHECK (deleted_rows >= 0),
    deleted_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, class)
);
CREATE TABLE platform_audit_chain_anchor (
    id uuid PRIMARY KEY,
    class text NOT NULL UNIQUE,
    through_block_no bigint NOT NULL CHECK (through_block_no >= 1),
    through_block_hash bytea NOT NULL CHECK (octet_length(through_block_hash) = 32),
    deleted_rows bigint NOT NULL CHECK (deleted_rows >= 0),
    deleted_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

-- The platform's audit signing keys (R27): ES256 pairs, the private half sealed in the vault
-- envelope with the `kid` as its associated data. Exactly one is ACTIVE.
CREATE TABLE audit_signing_key (
    id uuid PRIMARY KEY,
    kid text NOT NULL UNIQUE,
    public_jwk jsonb NOT NULL CHECK (jsonb_typeof(public_jwk) = 'object'),
    wrapped_private bytea NOT NULL,
    state text NOT NULL CHECK (state IN ('ACTIVE', 'RETIRED')),
    created_at timestamptz NOT NULL DEFAULT now(),
    retired_at timestamptz,
    CHECK ((state = 'RETIRED') = (retired_at IS NOT NULL))
);
CREATE UNIQUE INDEX audit_signing_key_one_active ON audit_signing_key ((true)) WHERE state = 'ACTIVE';

-- `audit-verifications` (R34): a log resource the verify job fills.
CREATE TABLE audit_verification (
    id uuid NOT NULL,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    scope text NOT NULL DEFAULT 'tenant' CHECK (scope IN ('tenant', 'platform')),
    class text,
    from_block bigint CHECK (from_block >= 1),
    to_block bigint CHECK (to_block >= 1),
    sample_rows integer CHECK (sample_rows >= 0),
    status text NOT NULL CHECK (status IN ('PENDING', 'OK', 'FAILED')),
    checked_blocks bigint NOT NULL DEFAULT 0,
    checked_rows bigint NOT NULL DEFAULT 0,
    first_failure jsonb,
    requested_by uuid,
    created_at timestamptz NOT NULL DEFAULT now(),
    completed_at timestamptz,
    PRIMARY KEY (tenant_id, id)
);

-- `audit-exports` (R36): the bundle's parts are rows, as the offboarding export's are.
CREATE TABLE audit_export (
    id uuid NOT NULL,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    scope text NOT NULL DEFAULT 'tenant' CHECK (scope IN ('tenant', 'platform')),
    class text,
    range_from timestamptz,
    range_to timestamptz,
    format text NOT NULL CHECK (format = 'kn-audit-export.v1'),
    status text NOT NULL CHECK (status IN ('PENDING', 'COMPLETE', 'FAILED', 'ERASED')),
    error_code text,
    block_count bigint NOT NULL DEFAULT 0,
    row_count bigint NOT NULL DEFAULT 0,
    requested_by uuid NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    completed_at timestamptz,
    expires_at timestamptz,
    PRIMARY KEY (tenant_id, id)
);
CREATE TABLE audit_export_part (
    id uuid NOT NULL,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    export_id uuid NOT NULL,
    n integer NOT NULL CHECK (n >= 1),
    name text NOT NULL,
    media_type text NOT NULL,
    bytes bytea NOT NULL,
    sha256 text NOT NULL CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    rows bigint NOT NULL CHECK (rows >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, export_id, n),
    FOREIGN KEY (tenant_id, export_id) REFERENCES audit_export (tenant_id, id) ON DELETE CASCADE
);

-- A record read's coalescing window (R12): one row per (actor, record) while a window is open.
CREATE TABLE audit_touch_window (
    id uuid NOT NULL,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    actor_id uuid NOT NULL,
    collection text NOT NULL,
    record_id uuid NOT NULL,
    window_id uuid NOT NULL,
    first_event_id uuid NOT NULL,
    org_node_id uuid NOT NULL,
    window_ends_at timestamptz NOT NULL,
    repeats bigint NOT NULL DEFAULT 0 CHECK (repeats >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, actor_id, collection, record_id)
);
CREATE INDEX audit_touch_window_due ON audit_touch_window (window_ends_at);

DO $$
DECLARE
    name text;
BEGIN
    FOREACH name IN ARRAY ARRAY['audit_block', 'audit_chain_anchor', 'audit_verification', 'audit_export', 'audit_export_part', 'audit_touch_window'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', name);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', name);
        EXECUTE format($p$CREATE POLICY tenant_isolation ON %I FOR ALL
            USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(),
                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
            WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(),
                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))$p$, name);
    END LOOP;
    FOREACH name IN ARRAY ARRAY['platform_audit_block', 'platform_audit_chain_anchor', 'audit_signing_key'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', name);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', name);
    END LOOP;
END $$;

-- R28: append-only by privilege. The default privileges gave the app role every DML privilege on
-- each table above; take back what an audit table never allows.
DO $$
DECLARE
    name text;
BEGIN
    FOREACH name IN ARRAY ARRAY['audit_event', 'platform_audit_event', 'audit_block', 'platform_audit_block'] LOOP
        EXECUTE format('REVOKE UPDATE, DELETE, TRUNCATE ON %I FROM %I', name, session_user);
    END LOOP;
    FOREACH name IN ARRAY ARRAY['audit_chain_anchor', 'platform_audit_chain_anchor'] LOOP
        EXECUTE format('REVOKE INSERT, UPDATE, DELETE, TRUNCATE ON %I FROM %I', name, session_user);
    END LOOP;
    -- Sealing writes the block position of a row, once; nothing else of a row ever changes.
    EXECUTE format('GRANT UPDATE (block_no, block_pos) ON audit_event TO %I', session_user);
    EXECUTE format('GRANT UPDATE (block_no, block_pos) ON platform_audit_event TO %I', session_user);
    -- The signing keys are the platform's own: only the owner's PlatformTx reaches them (forced RLS,
    -- no policy), and the application role holds no privilege on them at all.
    EXECUTE format('REVOKE ALL ON audit_signing_key FROM %I', session_user);
    -- An export's parts are deleted with the export; the row is only updated.
END $$;

-- A row is sealed once: its position never moves after it is set.
CREATE FUNCTION audit_seal_guard() RETURNS trigger
    LANGUAGE plpgsql
    SET search_path = pg_catalog, public
AS $$
BEGIN
    IF OLD.block_no IS NOT NULL AND (NEW.block_no IS DISTINCT FROM OLD.block_no OR NEW.block_pos IS DISTINCT FROM OLD.block_pos) THEN
        RAISE EXCEPTION 'kn.audit.sealed_row' USING ERRCODE = '42501';
    END IF;
    RETURN NEW;
END
$$;
CREATE TRIGGER audit_event_seal_guard BEFORE UPDATE ON audit_event
    FOR EACH ROW EXECUTE FUNCTION audit_seal_guard();
CREATE TRIGGER platform_audit_event_seal_guard BEFORE UPDATE ON platform_audit_event
    FOR EACH ROW EXECUTE FUNCTION audit_seal_guard();

-- R29: retention deletes whole sealed blocks, oldest first, and keeps an anchor so the next block's
-- `prev_hash` still resolves. The caller's own tenant only: the table's policy still applies.
CREATE FUNCTION audit_retention_delete(p_tenant uuid, p_class text, p_through bigint) RETURNS bigint
    LANGUAGE plpgsql
    SECURITY DEFINER
    SET search_path = pg_catalog, public
AS $$
DECLARE
    last_hash bytea;
    removed bigint;
    previous bigint;
BEGIN
    SELECT block_hash INTO last_hash FROM audit_block
     WHERE tenant_id = p_tenant AND class = p_class AND block_no = p_through;
    IF last_hash IS NULL THEN
        RAISE EXCEPTION 'kn.audit.no_such_block' USING ERRCODE = 'P0002';
    END IF;
    DELETE FROM audit_event
     WHERE tenant_id = p_tenant AND retention_class = p_class AND block_no IS NOT NULL AND block_no <= p_through;
    GET DIAGNOSTICS removed = ROW_COUNT;
    DELETE FROM audit_block WHERE tenant_id = p_tenant AND class = p_class AND block_no <= p_through;
    SELECT deleted_rows INTO previous FROM audit_chain_anchor WHERE tenant_id = p_tenant AND class = p_class;
    INSERT INTO audit_chain_anchor (id, tenant_id, class, through_block_no, through_block_hash, deleted_rows, deleted_at)
         VALUES (gen_random_uuid(), p_tenant, p_class, p_through, last_hash, removed + COALESCE(previous, 0), now())
    ON CONFLICT (tenant_id, class) DO UPDATE SET
        through_block_no = EXCLUDED.through_block_no,
        through_block_hash = EXCLUDED.through_block_hash,
        deleted_rows = EXCLUDED.deleted_rows,
        deleted_at = EXCLUDED.deleted_at;
    RETURN removed;
END
$$;

CREATE FUNCTION platform_audit_retention_delete(p_class text, p_through bigint) RETURNS bigint
    LANGUAGE plpgsql
    SECURITY DEFINER
    SET search_path = pg_catalog, public
AS $$
DECLARE
    last_hash bytea;
    removed bigint;
    previous bigint;
BEGIN
    SELECT block_hash INTO last_hash FROM platform_audit_block WHERE class = p_class AND block_no = p_through;
    IF last_hash IS NULL THEN
        RAISE EXCEPTION 'kn.audit.no_such_block' USING ERRCODE = 'P0002';
    END IF;
    DELETE FROM platform_audit_event WHERE retention_class = p_class AND block_no IS NOT NULL AND block_no <= p_through;
    GET DIAGNOSTICS removed = ROW_COUNT;
    DELETE FROM platform_audit_block WHERE class = p_class AND block_no <= p_through;
    SELECT deleted_rows INTO previous FROM platform_audit_chain_anchor WHERE class = p_class;
    INSERT INTO platform_audit_chain_anchor (id, class, through_block_no, through_block_hash, deleted_rows, deleted_at)
         VALUES (gen_random_uuid(), p_class, p_through, last_hash, removed + COALESCE(previous, 0), now())
    ON CONFLICT (class) DO UPDATE SET
        through_block_no = EXCLUDED.through_block_no,
        through_block_hash = EXCLUDED.through_block_hash,
        deleted_rows = EXCLUDED.deleted_rows,
        deleted_at = EXCLUDED.deleted_at;
    RETURN removed;
END
$$;

-- R41, R42: redaction removes personal members and nothing else, and leaves `leaf`, `salt` and the
-- commitments untouched, so the row and its block still verify. A member with no commitment is not
-- a personal member of this row and is left alone. A `details` member is named `details:<pointer>`
-- and set to null. Returns the rows changed.
CREATE FUNCTION audit_redact(p_tenant uuid, p_id uuid, p_members text[]) RETURNS integer
    LANGUAGE plpgsql
    SECURITY DEFINER
    SET search_path = pg_catalog, public
AS $$
DECLARE
    row_found audit_event%ROWTYPE;
    member text;
    done text[] := '{}';
BEGIN
    SELECT * INTO row_found FROM audit_event WHERE tenant_id = p_tenant AND id = p_id FOR UPDATE;
    IF NOT FOUND THEN
        RETURN 0;
    END IF;
    FOREACH member IN ARRAY p_members LOOP
        IF NOT (row_found.commitments ? member) OR member = ANY (row_found.redacted) THEN
            CONTINUE;
        END IF;
        CASE
            WHEN member = 'actorLogin' THEN row_found.actor_login := NULL;
            WHEN member = 'clientIp' THEN row_found.client_ip := NULL;
            WHEN member = 'userAgent' THEN row_found.user_agent := NULL;
            WHEN member = 'targetName' THEN row_found.target_name := NULL;
            WHEN member LIKE 'details:/%' THEN
                row_found.details := jsonb_set(
                    row_found.details,
                    string_to_array(substr(member, 10), '/'),
                    'null'::jsonb, false);
            ELSE CONTINUE;
        END CASE;
        done := done || member;
    END LOOP;
    IF cardinality(done) = 0 THEN
        RETURN 0;
    END IF;
    -- The seal guard only watches `block_no`; this update touches the personal columns and the list.
    UPDATE audit_event SET
        actor_login = row_found.actor_login, client_ip = row_found.client_ip,
        user_agent = row_found.user_agent, target_name = row_found.target_name,
        details = row_found.details, redacted = row_found.redacted || done
     WHERE tenant_id = p_tenant AND id = p_id;
    RETURN 1;
END
$$;

REVOKE ALL ON FUNCTION audit_retention_delete(uuid, text, bigint) FROM PUBLIC;
REVOKE ALL ON FUNCTION platform_audit_retention_delete(text, bigint) FROM PUBLIC;
REVOKE ALL ON FUNCTION audit_redact(uuid, uuid, text[]) FROM PUBLIC;
DO $$
BEGIN
    EXECUTE format('GRANT EXECUTE ON FUNCTION audit_retention_delete(uuid, text, bigint) TO %I', session_user);
    EXECUTE format('GRANT EXECUTE ON FUNCTION platform_audit_retention_delete(text, bigint) TO %I', session_user);
    EXECUTE format('GRANT EXECUTE ON FUNCTION audit_redact(uuid, uuid, text[]) TO %I', session_user);
END
$$;
