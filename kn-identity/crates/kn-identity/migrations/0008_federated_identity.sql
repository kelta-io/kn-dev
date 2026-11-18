-- Federated identities (kn-dev spec p5/06 → Federated identities, C10–C14).
--
-- One row links an external OpenID Provider's (issuer, `sub`) to one user of the tenant. It is
-- made only by proof at sign-in (a verified email and the provider's link rule, or the user's own
-- password) and found by (issuer, subject): deleting a provider keeps its links, and a new provider
-- of the same issuer finds them and rewrites `provider` at the next sign-in. One identity per user
-- per issuer (D5). `subject` is the IdP's identifier for the person: no route serves it.

CREATE TABLE identity.federated_identity (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES public.tenant (id) ON DELETE RESTRICT,
    user_id uuid NOT NULL,
    provider text NOT NULL CHECK (char_length(provider) BETWEEN 1 AND 100),
    issuer text NOT NULL CHECK (char_length(issuer) BETWEEN 1 AND 500),
    subject text NOT NULL CHECK (char_length(subject) BETWEEN 1 AND 255),
    linked_via text NOT NULL CHECK (linked_via IN ('verified-email', 'confirm-password')),
    email_at_link text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    last_sign_in_at timestamptz,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, issuer, subject),
    UNIQUE (tenant_id, issuer, user_id),
    FOREIGN KEY (tenant_id, user_id) REFERENCES public.platform_user (tenant_id, id) ON DELETE RESTRICT
);
CREATE INDEX federated_identity_user ON identity.federated_identity (tenant_id, user_id, created_at);

ALTER TABLE identity.federated_identity ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY identity.federated_identity FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON identity.federated_identity FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

-- C14: an unlink ends the sessions the identity opened, and their grants.
ALTER TABLE identity.grant DROP CONSTRAINT grant_revoke_reason_check;
ALTER TABLE identity.grant ADD CONSTRAINT grant_revoke_reason_check CHECK (
    revoke_reason IN ('sign-out', 'refresh-reuse', 'code-reuse', 'client-revoke', 'password-change',
                     'user-inactive', 'tenant-inactive', 'admin-reset', 'client-deleted', 'client-inactive',
                     'client-changed', 'admin-revoke', 'grant-limit', 'identity-unlinked'));
