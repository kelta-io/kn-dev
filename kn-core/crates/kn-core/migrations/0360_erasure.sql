-- Kelta Next core schema 0360 (kn-dev spec p10/08): erasure, retention and legal hold.
--
-- 1. The field and collection attributes (R1, R13): `field.erasure_action`,
--    `field.erasure_replacement`, `collection.erasure_delete_allowed`, `seal_rule.allow_erasure`.
-- 2. `retention_policy`, `erasure_rule` (config types, children of `collection`), `legal_hold`,
--    `erasure_request` and `erasure_request_item` (tenant data).
-- 3. `record_tombstone` (p10/17 R16) is the one tombstone table: an erasure writes its proof there
--    (R16): the mode, the erased field names, its request and its policy. It holds no value.
-- 4. The ledger's append-only guard lets one write through: an erasure's (R44), flagged by kn-db's
--    `TenantTx::erasure_write`.
ALTER TABLE field
    ADD COLUMN erasure_action text CHECK (erasure_action IN ('clear', 'replace', 'keep')),
    ADD COLUMN erasure_replacement text CHECK (char_length(erasure_replacement) <= 200);
ALTER TABLE collection ADD COLUMN erasure_delete_allowed boolean NOT NULL DEFAULT true;
ALTER TABLE seal_rule ADD COLUMN allow_erasure boolean NOT NULL DEFAULT true;

CREATE TABLE retention_policy (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    collection_id uuid NOT NULL,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100),
    description text,
    active boolean NOT NULL DEFAULT false,
    basis_field text NOT NULL,
    retain_days integer NOT NULL CHECK (retain_days BETWEEN 1 AND 36500),
    condition text,
    action text NOT NULL CHECK (action IN ('anonymize', 'delete')),
    attachments text NOT NULL DEFAULT 'delete' CHECK (attachments IN ('delete', 'keep')),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, collection_id, name),
    FOREIGN KEY (tenant_id, collection_id) REFERENCES collection (tenant_id, id) ON DELETE CASCADE
);

CREATE TABLE erasure_reason (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    key text NOT NULL CHECK (key ~ '^[a-z][a-z0-9-]{0,99}$'),
    display_name text NOT NULL CHECK (char_length(display_name) BETWEEN 1 AND 200),
    active boolean NOT NULL DEFAULT true,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, key)
);

CREATE TABLE erasure_rule (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    collection_id uuid NOT NULL,
    reference_field text NOT NULL,
    action text NOT NULL CHECK (action IN ('include', 'exclude')),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, collection_id, reference_field),
    FOREIGN KEY (tenant_id, collection_id) REFERENCES collection (tenant_id, id) ON DELETE CASCADE
);

CREATE TABLE legal_hold (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 200),
    reason text CHECK (char_length(reason) <= 2000),
    scope_type text NOT NULL CHECK (scope_type IN ('subject', 'collection')),
    subject_collection text,
    subject_id text CHECK (subject_id ~* '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'),
    collection text,
    condition text,
    freeze_updates boolean NOT NULL DEFAULT false,
    suspend_audit_retention boolean NOT NULL DEFAULT true,
    status text NOT NULL DEFAULT 'ACTIVE' CHECK (status IN ('ACTIVE', 'RELEASED')),
    expires_at timestamptz,
    placed_by uuid,
    placed_at timestamptz NOT NULL DEFAULT now(),
    released_by text,
    released_at timestamptz,
    release_note text CHECK (char_length(release_note) <= 500),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    CHECK ((scope_type = 'subject' AND subject_collection IS NOT NULL AND subject_id IS NOT NULL)
        OR (scope_type = 'collection' AND collection IS NOT NULL))
);
CREATE INDEX legal_hold_active ON legal_hold (tenant_id) WHERE status = 'ACTIVE';

CREATE TABLE erasure_request (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    subject_collection text NOT NULL,
    subject_id text NOT NULL CHECK (subject_id ~* '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'),
    mode text NOT NULL CHECK (mode IN ('anonymize', 'delete')),
    reason_key text NOT NULL,
    attachments text NOT NULL DEFAULT 'delete' CHECK (attachments IN ('delete', 'keep')),
    note text CHECK (char_length(note) <= 500),
    status text NOT NULL DEFAULT 'PLANNING' CHECK (status IN
        ('PLANNING', 'PLANNED', 'CONFIRMED', 'RUNNING', 'COMPLETED', 'PARTIAL', 'FAILED', 'CANCELLED')),
    counts jsonb NOT NULL DEFAULT '{}'::jsonb,
    surfaces jsonb NOT NULL DEFAULT '{}'::jsonb,
    confirm_counts integer,
    not_before timestamptz,
    requested_by uuid,
    confirmed_by uuid,
    planned_at timestamptz,
    confirmed_at timestamptz,
    started_at timestamptz,
    finished_at timestamptz,
    cursor jsonb,
    -- R43: per collection, the seal-rule `overrideBy` permissions the confirmer held when confirming
    -- (permission names only): a delete erasure of a sealed record passes only where they cover it.
    override_permissions jsonb NOT NULL DEFAULT '{}'::jsonb,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id)
);
CREATE INDEX erasure_request_open ON erasure_request (tenant_id, status);

CREATE TABLE erasure_request_item (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    request_id uuid NOT NULL,
    collection text NOT NULL,
    record_id uuid NOT NULL,
    depth integer NOT NULL DEFAULT 0,
    outcome text,
    at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, request_id, collection, record_id),
    FOREIGN KEY (tenant_id, request_id) REFERENCES erasure_request (tenant_id, id) ON DELETE CASCADE
);

DO $$
DECLARE t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['retention_policy', 'erasure_reason', 'erasure_rule', 'legal_hold', 'erasure_request', 'erasure_request_item']
    LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', t);
        EXECUTE format($p$CREATE POLICY tenant_isolation ON %I FOR ALL
            USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
            WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))$p$, t);
    END LOOP;
END $$;

-- R16: the tombstone of an erasure is the p10/17 row with the proof members.
ALTER TABLE record_tombstone
    ADD COLUMN erasure_mode text CHECK (erasure_mode IN ('anonymize', 'delete', 'anonymized-instead')),
    ADD COLUMN erased_fields jsonb,
    ADD COLUMN request_id uuid,
    ADD COLUMN policy text;
CREATE UNIQUE INDEX record_tombstone_erasure_once
    ON record_tombstone (tenant_id, collection, record_id, erasure_mode) WHERE erasure_mode IS NOT NULL;

-- R44: a ledger entry takes one write, an erasure's, which kn-db flags in the transaction
-- (`kn.erasure_write`). Deletes and truncates are refused as before.
CREATE OR REPLACE FUNCTION kn_ledger_append_only() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'UPDATE' AND TG_LEVEL = 'ROW' AND current_setting('kn.erasure_write', true) = 'on' THEN
        RETURN NEW;
    END IF;
    RAISE EXCEPTION 'kn.ledger.append_only' USING ERRCODE = 'P0001';
END
$$;

-- R12, R14: an erasure's write is `ERASURE` and leaves one `ERASED` version.
ALTER TABLE data_record_version DROP CONSTRAINT data_record_version_change_source_check;
ALTER TABLE data_record_version ADD CONSTRAINT data_record_version_change_source_check
    CHECK (change_source IN ('API', 'WORKFLOW', 'SYSTEM', 'IMPORT', 'APPROVAL', 'BULK', 'CALCULATION', 'ERASURE'));
ALTER TABLE data_record_version DROP CONSTRAINT data_record_version_change_type_check;
ALTER TABLE data_record_version ADD CONSTRAINT data_record_version_change_type_check
    CHECK (change_type IN ('CREATED', 'UPDATED', 'DELETED', 'ERASED'));
