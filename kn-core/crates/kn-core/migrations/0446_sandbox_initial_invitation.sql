-- P6/03 initial copy can change the first admin's profile generation. Preserve one
-- immutable creation authority; its normal identity_creation_receipt is emitted only
-- when the initially authorized copy is settled.
CREATE TABLE sandbox_initial_invitation (
    tenant_id uuid PRIMARY KEY REFERENCES tenant(id) ON DELETE RESTRICT,
    operation_id uuid NOT NULL UNIQUE,
    parent_tenant_id uuid NOT NULL REFERENCES tenant(id) ON DELETE RESTRICT,
    sandbox_row_id uuid NOT NULL,
    provision_run_id uuid NOT NULL,
    user_id uuid NOT NULL,
    subject_generation text NOT NULL CHECK (char_length(subject_generation) = 130 AND subject_generation ~ '^[A-Za-z0-9_-]+$'),
    initiator jsonb NOT NULL CHECK (jsonb_typeof(initiator) = 'object'),
    created_at timestamptz NOT NULL DEFAULT now(),
    CHECK (tenant_id <> parent_tenant_id)
);
ALTER TABLE sandbox_initial_invitation ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY sandbox_initial_invitation FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON sandbox_initial_invitation FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
CREATE TRIGGER sandbox_initial_invitation_immutable BEFORE UPDATE OR DELETE ON sandbox_initial_invitation
    FOR EACH ROW EXECUTE FUNCTION kn_identity_creation_immutable();
