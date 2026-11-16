-- Kelta Next core schema 0091 (kn-dev spec p5/02): `auth_method` is the `auth-methods` collection,
-- how a tenant's users sign in. `user_types` and `mfa` are checked by the hook `auth-method-rules`
-- against their kn-protocol schemas and the served values, never by a CHECK, so a later slice
-- serves a new kind, user type or MFA rule with no migration.
--
-- The lockout guard (C3): a tenant keeps at least one enabled method whose `user_types` holds
-- `INTERNAL`. Core checks it once per transaction that wrote a row, before commit, on every path
-- it owns (`409 AUTH_METHODS_LOCKOUT`). The deferred constraint trigger below is the backstop for a
-- path that skipped it: it runs at commit, after every statement of the transaction, so a delete
-- followed by a create of the same method passes when the end state does. A tenant that is gone
-- (none is deleted while it has rows: the foreign key restricts) is not checked.
CREATE TABLE auth_method (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (name ~ '^[a-z][a-z0-9-]*$' AND char_length(name) <= 63),
    kind text NOT NULL,
    label text CHECK (char_length(label) BETWEEN 1 AND 100),
    position integer NOT NULL DEFAULT 100 CHECK (position BETWEEN 0 AND 999),
    enabled boolean NOT NULL DEFAULT true,
    user_types jsonb NOT NULL DEFAULT '["INTERNAL"]'::jsonb,
    provider text CHECK (char_length(provider) <= 100),
    mfa jsonb NOT NULL DEFAULT '{"required":"never"}'::jsonb,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);
CREATE INDEX auth_method_kind ON auth_method (tenant_id, kind);

ALTER TABLE auth_method ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY auth_method FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON auth_method FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE FUNCTION auth_method_lockout_check() RETURNS trigger
    LANGUAGE plpgsql AS $$
DECLARE
    t uuid := COALESCE(NEW.tenant_id, OLD.tenant_id);
BEGIN
    IF EXISTS (SELECT 1 FROM tenant WHERE id = t)
       AND NOT EXISTS (
           SELECT 1 FROM auth_method
           WHERE tenant_id = t AND enabled AND user_types ? 'INTERNAL'
       ) THEN
        RAISE EXCEPTION 'AUTH_METHODS_LOCKOUT: the tenant would have no enabled INTERNAL sign-in method'
            USING ERRCODE = '23514';
    END IF;
    RETURN NULL;
END;
$$;

CREATE CONSTRAINT TRIGGER auth_method_lockout
    AFTER INSERT OR UPDATE OR DELETE ON auth_method
    DEFERRABLE INITIALLY DEFERRED
    FOR EACH ROW EXECUTE FUNCTION auth_method_lockout_check();

-- Spec p5/02 C9: `ui-messages` area `identity` holds kn-identity's copy.
ALTER TABLE ui_message DROP CONSTRAINT ui_message_area_check;
ALTER TABLE ui_message ADD CONSTRAINT ui_message_area_check CHECK (area IN ('setup', 'app', 'identity'));
