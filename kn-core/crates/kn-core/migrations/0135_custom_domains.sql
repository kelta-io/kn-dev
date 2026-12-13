-- Kelta Next core schema 0135 (kn-dev spec p9/10, custom domains to a node).
--
-- Tenant tables (forced `tenant_isolation`):
--
-- - `org_node_domain` is the `org-node-domains` data collection (C1, R3): one row per host per
--   tenant, bound to one node of the tenant's tree (`ON DELETE RESTRICT`, R7). `token` and
--   `record_name` are the row's proof (R9), fixed at the add. `status` follows the platform table
--   `custom_host` (R12): `ACTIVE` only while the row holds its host. The certificate columns mirror
--   `custom_host_certificate` (R15).
-- - `org_node_domain_check` is the `org-node-domain-checks` log (R11): the last
--   `domains.check.history-size` checks of each domain, deleted with it.
--
-- The daily add count of R8 is the `period` quota `quota.custom-domain-adds-per-day` in
-- `quota_usage` (spec p2/06), so no table of its own.
--
-- Platform tables (RLS enabled and forced, no policy: only a `PlatformTx` reads them, C18):
--
-- - `custom_host`: each host's one holder (R12), the only source of routing (R18). Written only in
--   the labelled `PlatformTx`s `domain claim`, `custom-host release` and `custom-host move`.
--   `generation` changes whenever the holder changes; it comes from the sequence
--   `custom_host_generation`, so a released and claimed again host never reuses a generation.
--   `record_name` and `record_value` are the holder's published proof (public, R9), so a claim
--   decides whether the holder's proof is still present without reading another tenant's row.
-- - `custom_host_certificate`: the host's certificate of its current generation (R15, R16); the
--   key is a vault reference, never a column value.
-- - `custom_host_revocation`: certificates a release took out of service, waiting for the CA's
--   revocation (R6). Written in the release's own transaction, so a crash never loses one.
-- - `custom_host_key`: each certificate key (R15), sealed in the vault's platform envelope (slot
--   `kn-core/custom-host-tls-key`, credential = row id, binding `{host, generation}`). It goes
--   with its host's `custom_host` row (a release or a takeover deletes the key in the same
--   transaction, R6). `custom_host_certificate.key_ref` and `order_key_ref` name rows here.
-- - `acme_account`: the platform's ACME account per directory (R15), its key sealed in the
--   platform envelope (slot `kn-core/acme-account-key`, binding `{directoryUrl}`). Created under
--   an advisory lock, so two jobs never create two.
-- - `acme_order_start`: when each order started, for `domains.acme.max-orders-per-hour`; rows
--   older than an hour are deleted when an order starts.

CREATE TABLE org_node_domain (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    host text NOT NULL CHECK (host = lower(host) AND char_length(host) BETWEEN 1 AND 253),
    org_node_id uuid NOT NULL,
    status text NOT NULL CHECK (status IN ('PENDING', 'ACTIVE', 'LAPSED')),
    token text NOT NULL CHECK (char_length(token) = 43),
    record_name text NOT NULL CHECK (char_length(record_name) BETWEEN 1 AND 253),
    proof_missing_since timestamptz,
    last_checked_at timestamptz,
    last_check_result text CHECK (last_check_result IN
        ('VERIFIED', 'RECORD_MISSING', 'IN_USE', 'TAKEOVER_PENDING', 'DNS_ERROR')),
    lapsed_reason text CHECK (lapsed_reason IN ('proof-missing', 'taken-over', 'reserved')),
    status_changed_at timestamptz NOT NULL DEFAULT now(),
    last_api_check_at timestamptz,
    certificate_status text NOT NULL DEFAULT 'NONE'
        CHECK (certificate_status IN ('NONE', 'PENDING', 'ISSUED', 'FAILED')),
    certificate_not_after timestamptz,
    certificate_error_type text,
    certificate_error_detail text,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    CONSTRAINT org_node_domain_tenant_id_host_key UNIQUE (tenant_id, host),
    CHECK ((status = 'LAPSED') = (lapsed_reason IS NOT NULL)),
    FOREIGN KEY (tenant_id, org_node_id) REFERENCES org_node (tenant_id, id) ON DELETE RESTRICT
);
CREATE INDEX org_node_domain_created ON org_node_domain (tenant_id, created_at DESC, id DESC);
CREATE INDEX ix_org_node_domain_node ON org_node_domain (tenant_id, org_node_id);
CREATE INDEX ix_org_node_domain_due ON org_node_domain (tenant_id, status, last_checked_at);

CREATE TABLE org_node_domain_check (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    domain_id uuid NOT NULL,
    result text NOT NULL CHECK (result IN
        ('VERIFIED', 'RECORD_MISSING', 'IN_USE', 'TAKEOVER_PENDING', 'DNS_ERROR')),
    checked_at timestamptz NOT NULL,
    record_name text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, domain_id) REFERENCES org_node_domain (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX org_node_domain_check_created ON org_node_domain_check (tenant_id, created_at DESC, id DESC);
CREATE INDEX ix_org_node_domain_check_domain ON org_node_domain_check (tenant_id, domain_id, checked_at DESC, id DESC);

ALTER TABLE org_node_domain ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY org_node_domain FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON org_node_domain FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

ALTER TABLE org_node_domain_check ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY org_node_domain_check FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON org_node_domain_check FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

CREATE SEQUENCE custom_host_generation;

CREATE TABLE custom_host (
    host text PRIMARY KEY CHECK (host = lower(host) AND char_length(host) BETWEEN 1 AND 253),
    tenant_id uuid NOT NULL,
    domain_id uuid NOT NULL,
    org_node_id uuid NOT NULL,
    generation bigint NOT NULL CHECK (generation > 0),
    record_name text NOT NULL,
    record_value text NOT NULL,
    contender_domain_id uuid,
    contender_tenant_id uuid,
    contender_seen_at timestamptz,
    updated_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT custom_host_tenant_id_domain_id_key UNIQUE (tenant_id, domain_id),
    CHECK ((contender_domain_id IS NULL) = (contender_seen_at IS NULL)),
    CHECK ((contender_domain_id IS NULL) = (contender_tenant_id IS NULL))
);
CREATE INDEX ix_custom_host_domain ON custom_host (domain_id);

CREATE TABLE custom_host_certificate (
    host text PRIMARY KEY REFERENCES custom_host (host) ON DELETE CASCADE,
    generation bigint NOT NULL,
    status text NOT NULL CHECK (status IN ('PENDING', 'ISSUED', 'FAILED')),
    chain_pem text,
    not_after timestamptz,
    key_ref uuid,
    error_type text,
    error_detail text,
    next_attempt_at timestamptz,
    attempts integer NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    -- The order in flight (R15, R17): bound to the generation it started under. The challenge
    -- digest is what R17 serves while the order waits on `tls-alpn-01`.
    order_generation bigint,
    order_started_at timestamptz,
    order_key_ref uuid,
    authorization_url text,
    challenge_digest text CHECK (challenge_digest IS NULL OR char_length(challenge_digest) = 43),
    -- The last order's failure (R16: a failed renewal keeps the old chain), mirrored as FAILED.
    last_error_at timestamptz,
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE custom_host_key (
    id uuid PRIMARY KEY,
    host text NOT NULL REFERENCES custom_host (host) ON DELETE CASCADE,
    generation bigint NOT NULL,
    envelope bytea NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ix_custom_host_key_host ON custom_host_key (host);

CREATE TABLE acme_account (
    id uuid PRIMARY KEY,
    directory_url text NOT NULL UNIQUE,
    account_url text,
    envelope bytea NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE acme_order_start (
    id uuid PRIMARY KEY,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ix_acme_order_start_created_at ON acme_order_start (created_at);

CREATE TABLE custom_host_revocation (
    id uuid PRIMARY KEY,
    host text NOT NULL,
    tenant_id uuid NOT NULL,
    generation bigint NOT NULL,
    -- An issued chain to revoke, or only an open authorization to deactivate (R15, best effort).
    chain_pem text,
    authorization_url text,
    attempts integer NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    next_attempt_at timestamptz NOT NULL DEFAULT now(),
    created_at timestamptz NOT NULL DEFAULT now(),
    CHECK (chain_pem IS NOT NULL OR authorization_url IS NOT NULL)
);
CREATE INDEX ix_custom_host_revocation_due ON custom_host_revocation (next_attempt_at);

DO $$
DECLARE
    name text;
BEGIN
    FOREACH name IN ARRAY ARRAY['custom_host', 'custom_host_certificate',
                                'custom_host_revocation', 'custom_host_key', 'acme_account',
                                'acme_order_start'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', name);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', name);
    END LOOP;
END $$;
