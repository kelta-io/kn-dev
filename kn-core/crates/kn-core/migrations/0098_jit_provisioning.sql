-- Kelta Next core schema 0098 (kn-dev spec p5/07): just-in-time provisioning.
--
-- `oidc_provider.provisioning` is the `oidc-providers` field `provisioning`
-- (`oidc-provider-provisioning.v1`): null keeps p5/06's behavior.
--
-- `federated_user_receipt` binds an external identity (issuer, the SHA-256 of its `sub`) to the user
-- a create made, in the create's transaction. kn-identity writes the link only after core answers;
-- a create that committed here and failed before the link answers the same user to the next
-- attempt instead of `PROVISIONING_EMAIL_TAKEN` forever (spec C6). Core never holds `sub` itself.
-- It is never served. A user's anonymization deletes its receipts (a `users` effect); the foreign
-- key cascades only when a user row is removed outright.
ALTER TABLE oidc_provider ADD COLUMN provisioning jsonb;

CREATE TABLE federated_user_receipt (
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    issuer text NOT NULL CHECK (char_length(issuer) BETWEEN 1 AND 500),
    subject_sha256 bytea NOT NULL CHECK (octet_length(subject_sha256) = 32),
    user_id uuid NOT NULL,
    provider text NOT NULL CHECK (provider ~ '^[a-z][a-z0-9-]*$' AND char_length(provider) <= 63),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, issuer, subject_sha256),
    FOREIGN KEY (tenant_id, user_id) REFERENCES platform_user (tenant_id, id) ON DELETE CASCADE
);

CREATE INDEX ix_federated_user_receipt_user ON federated_user_receipt (tenant_id, user_id);

ALTER TABLE federated_user_receipt ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY federated_user_receipt FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON federated_user_receipt FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
        NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
        NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
