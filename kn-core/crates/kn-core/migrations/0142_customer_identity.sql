-- Kelta Next core schema 0142 (kn-dev spec p9/09, customer-brought identity).
--
-- Tenant tables (forced `tenant_isolation`):
--
-- - `org_node_email_domain` is the `org-node-email-domains` data collection (R1, R3): one row per
--   mail domain per tenant (C1: never per platform), bound to one node of the tenant's tree (`ON
--   DELETE RESTRICT`, R7). `token` and `record_name` are the row's proof (R9, slice p9/10's
--   machine), fixed at the add. `sign_in_method` names an `auth-methods` row by name (R23).
--   There is no platform table: a `VERIFIED` check makes the row `ACTIVE` in its own `TenantTx`
--   (R10), so there is no takeover and no `taken-over` lapse.
-- - `org_node_email_domain_check` is the `org-node-email-domain-checks` log (R9): the last
--   `domains.check.history-size` checks of each email domain, deleted with it.
--
-- The daily add count of R8 is the `period` quota `quota.email-domain-adds-per-day` in
-- `quota_usage` (spec p2/06), so no table of its own.
--
-- `oidc_provider.org_node_id` and `auth_method.org_node_id` (R12): the node a provider or method
-- is bound to, never the root (the root's id is the tenant's), null for a tenant-wide row. The
-- foreign keys (`RESTRICT`) back the `org-nodes` delete guard. `kn_auth_methods_usable` counts
-- only tenant-wide methods (R13): a node-bound method never signs in a root assignment.
--
-- Platform table: `setting_definition.combine` (R24, C15): how a definition's `org-node` values
-- combine along a node's path; null takes the nearest value (spec p9/08 R1).

CREATE TABLE org_node_email_domain (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    domain text NOT NULL CHECK (domain = lower(domain) AND char_length(domain) BETWEEN 1 AND 253),
    org_node_id uuid NOT NULL,
    sign_in_method text CHECK (sign_in_method IS NULL OR char_length(sign_in_method) BETWEEN 1 AND 63),
    status text NOT NULL CHECK (status IN ('PENDING', 'ACTIVE', 'LAPSED')),
    token text NOT NULL CHECK (char_length(token) = 43),
    record_name text NOT NULL CHECK (char_length(record_name) BETWEEN 1 AND 253),
    proof_missing_since timestamptz,
    last_checked_at timestamptz,
    last_check_result text CHECK (last_check_result IN ('VERIFIED', 'RECORD_MISSING', 'DNS_ERROR')),
    lapsed_reason text CHECK (lapsed_reason IN ('proof-missing', 'reserved')),
    status_changed_at timestamptz NOT NULL DEFAULT now(),
    last_api_check_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    CONSTRAINT org_node_email_domain_tenant_id_domain_key UNIQUE (tenant_id, domain),
    CHECK ((status = 'LAPSED') = (lapsed_reason IS NOT NULL)),
    FOREIGN KEY (tenant_id, org_node_id) REFERENCES org_node (tenant_id, id) ON DELETE RESTRICT
);
CREATE INDEX org_node_email_domain_created ON org_node_email_domain (tenant_id, created_at DESC, id DESC);
CREATE INDEX ix_org_node_email_domain_node ON org_node_email_domain (tenant_id, org_node_id);
CREATE INDEX ix_org_node_email_domain_due ON org_node_email_domain (tenant_id, status, last_checked_at);
CREATE INDEX ix_org_node_email_domain_method ON org_node_email_domain (tenant_id, sign_in_method)
    WHERE sign_in_method IS NOT NULL;

CREATE TABLE org_node_email_domain_check (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    domain_id uuid NOT NULL,
    result text NOT NULL CHECK (result IN ('VERIFIED', 'RECORD_MISSING', 'DNS_ERROR')),
    checked_at timestamptz NOT NULL,
    record_name text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, domain_id) REFERENCES org_node_email_domain (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX org_node_email_domain_check_created
    ON org_node_email_domain_check (tenant_id, created_at DESC, id DESC);
CREATE INDEX ix_org_node_email_domain_check_domain
    ON org_node_email_domain_check (tenant_id, domain_id, checked_at DESC, id DESC);

ALTER TABLE org_node_email_domain ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY org_node_email_domain FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON org_node_email_domain FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

ALTER TABLE org_node_email_domain_check ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY org_node_email_domain_check FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON org_node_email_domain_check FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

-- R12: node-bound providers and methods. The root is never named (its id is the tenant's).
ALTER TABLE oidc_provider ADD COLUMN org_node_id uuid,
    ADD CONSTRAINT oidc_provider_not_root CHECK (org_node_id IS NULL OR org_node_id <> tenant_id),
    ADD CONSTRAINT oidc_provider_org_node_fkey
        FOREIGN KEY (tenant_id, org_node_id) REFERENCES org_node (tenant_id, id) ON DELETE RESTRICT;
CREATE INDEX ix_oidc_provider_node ON oidc_provider (tenant_id, org_node_id) WHERE org_node_id IS NOT NULL;

ALTER TABLE auth_method ADD COLUMN org_node_id uuid,
    ADD CONSTRAINT auth_method_not_root CHECK (org_node_id IS NULL OR org_node_id <> tenant_id),
    ADD CONSTRAINT auth_method_org_node_fkey
        FOREIGN KEY (tenant_id, org_node_id) REFERENCES org_node (tenant_id, id) ON DELETE RESTRICT;
CREATE INDEX ix_auth_method_node ON auth_method (tenant_id, org_node_id) WHERE org_node_id IS NOT NULL;

-- R13: only a tenant-wide method keeps the tenant's administrators in.
CREATE OR REPLACE FUNCTION kn_auth_methods_usable(t uuid) RETURNS boolean
    LANGUAGE sql STABLE AS $$
    SELECT EXISTS (
        SELECT 1 FROM auth_method m
        WHERE m.tenant_id = t AND m.enabled AND m.user_types ? 'INTERNAL' AND m.org_node_id IS NULL
          AND (m.provider IS NULL OR EXISTS (
              SELECT 1 FROM oidc_provider p
              JOIN credential c ON c.tenant_id = p.tenant_id AND c.name = p.credential
              JOIN credential_secret s ON s.tenant_id = c.tenant_id AND s.credential_id = c.id
              WHERE p.tenant_id = m.tenant_id AND p.name = m.provider
                AND p.discovered_at IS NOT NULL AND c.active))
          AND (m.profiles IS NULL OR EXISTS (
              SELECT 1 FROM profile pr
              WHERE pr.tenant_id = m.tenant_id AND m.profiles ? pr.name
                AND EXISTS (
                    SELECT 1 FROM profile_system_permission g
                    JOIN permission k ON k.tenant_id = g.tenant_id AND k.name = g.permission_name
                    WHERE g.tenant_id = pr.tenant_id AND g.profile_id = pr.id
                      AND g.permission_name = 'MANAGE_USERS')
                AND EXISTS (
                    SELECT 1 FROM platform_user u
                    WHERE u.tenant_id = pr.tenant_id AND u.profile_id = pr.id
                      AND u.status = 'ACTIVE' AND u.user_type = 'INTERNAL')))
    )
$$;

ALTER TABLE setting_definition ADD COLUMN combine text
    CHECK (combine IN ('intersect', 'union', 'any', 'max', 'min-nonzero'));
