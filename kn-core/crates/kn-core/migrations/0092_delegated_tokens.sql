-- Kn-dev spec p5/01, delegated tokens.

-- C2: whether a module may use the permission for a caller (`permissions.delegated`). The seed sets
-- it false on every platformOnly permission and on each one that lets its holder create a
-- credential or a standing authority that outlives the token.
ALTER TABLE permission ADD COLUMN delegation_grantable boolean NOT NULL DEFAULT true;

-- C6: an install's delegated grants live in a second service profile, `delegation`, held by no
-- user. A CHECK keeps it a service profile; a trigger keeps every user off it.
ALTER TABLE profile ADD COLUMN delegation boolean NOT NULL DEFAULT false;
ALTER TABLE profile ADD CONSTRAINT profile_delegation_is_service CHECK (NOT delegation OR service_principal);

CREATE FUNCTION kn_delegation_profile_unheld() RETURNS trigger LANGUAGE plpgsql
    SET search_path = pg_catalog, public AS $$
BEGIN
 IF NEW.profile_id IS NOT NULL AND EXISTS (
     SELECT 1 FROM profile p
     WHERE p.tenant_id = NEW.tenant_id AND p.id = NEW.profile_id AND p.delegation) THEN
  RAISE EXCEPTION 'a delegation profile is held by no user' USING ERRCODE = 'check_violation';
 END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER platform_user_delegation_profile BEFORE INSERT OR UPDATE OF profile_id ON platform_user
    FOR EACH ROW EXECUTE FUNCTION kn_delegation_profile_unheld();

-- C4: the install's and each apply's delegated grants, beside `grants` (`API_ACCESS` included);
-- NULL for a version that declares none and has no acting route.
ALTER TABLE tenant_module ADD COLUMN delegated_grants jsonb;
ALTER TABLE tenant_module ADD COLUMN delegation_profile_id uuid;
ALTER TABLE tenant_module_apply ADD COLUMN delegated_grants jsonb;

-- C17: a write made with a delegated token names the module's principal beside the caller.
ALTER TABLE data_record_version ADD COLUMN changed_via uuid;

-- C18: an audit event caused by a delegated request names the principal it came through.
ALTER TABLE audit_event ADD COLUMN actor_via_id uuid;
