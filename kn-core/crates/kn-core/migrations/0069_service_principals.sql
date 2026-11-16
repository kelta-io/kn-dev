-- Spec p4/02 C14: a module install's service principal is a `SERVICE` user. It has no email,
-- username or credential, its status is ACTIVE or INACTIVE only, and `retired_at` marks one whose
-- install was uninstalled (C16): only a SERVICE row is retired, and a retired row stays INACTIVE.
ALTER TABLE platform_user ALTER COLUMN email DROP NOT NULL;
ALTER TABLE platform_user DROP CONSTRAINT platform_user_user_type_check;
ALTER TABLE platform_user
    ADD CONSTRAINT platform_user_user_type_check CHECK (user_type IN ('INTERNAL', 'PORTAL', 'SERVICE')),
    ADD CONSTRAINT platform_user_service_email CHECK ((user_type = 'SERVICE') = (email IS NULL)),
    ADD CONSTRAINT platform_user_service_username CHECK (user_type <> 'SERVICE' OR username IS NULL),
    ADD CONSTRAINT platform_user_service_status CHECK (user_type <> 'SERVICE' OR status IN ('ACTIVE', 'INACTIVE')),
    ADD COLUMN retired_at timestamptz,
    ADD CONSTRAINT platform_user_service_retired
        CHECK (retired_at IS NULL OR (user_type = 'SERVICE' AND status = 'INACTIVE'));

-- Spec p4/02 C15: each principal holds its own profile, and a service profile is held by one
-- SERVICE user (the `ServiceUsers` validator also keeps every other user off it).
ALTER TABLE profile ADD COLUMN service_principal boolean NOT NULL DEFAULT false;
CREATE UNIQUE INDEX platform_user_service_profile ON platform_user (tenant_id, profile_id)
    WHERE user_type = 'SERVICE';

-- Spec p4/02 C15a: whether a module's principal may be granted the permission. The catalog's seed
-- sets it false on the entries that would let a principal reach beyond its install.
ALTER TABLE permission ADD COLUMN service_grantable boolean NOT NULL DEFAULT true;

-- Spec p4/02 C18: a service principal never holds the platform-admin grant. A CHECK cannot read
-- `platform_user`, so a trigger refuses an in-effect grant whose grantee is a SERVICE row, and a
-- second one keeps a row from becoming or ceasing to be SERVICE, so a grantee cannot become one.
CREATE FUNCTION kn_platform_admin_not_service() RETURNS trigger LANGUAGE plpgsql
    SET search_path = pg_catalog, public AS $$
BEGIN
 IF NEW.revoked_at IS NULL AND EXISTS (
     SELECT 1 FROM platform_user u
     WHERE u.tenant_id = NEW.grantee_tenant_id AND u.id = NEW.grantee_user_id AND u.user_type = 'SERVICE') THEN
  RAISE EXCEPTION 'a service principal cannot hold the platform-admin grant' USING ERRCODE = 'check_violation';
 END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER platform_admin_not_service BEFORE INSERT OR UPDATE ON platform_admin
    FOR EACH ROW EXECUTE FUNCTION kn_platform_admin_not_service();

CREATE FUNCTION kn_platform_user_service_kind() RETURNS trigger LANGUAGE plpgsql
    SET search_path = pg_catalog, public AS $$
BEGIN
 IF NEW.user_type IS DISTINCT FROM OLD.user_type AND 'SERVICE' IN (NEW.user_type, OLD.user_type) THEN
  RAISE EXCEPTION 'a user never becomes or stops being a service principal' USING ERRCODE = 'check_violation';
 END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER platform_user_service_kind BEFORE UPDATE OF user_type ON platform_user
    FOR EACH ROW EXECUTE FUNCTION kn_platform_user_service_kind();
