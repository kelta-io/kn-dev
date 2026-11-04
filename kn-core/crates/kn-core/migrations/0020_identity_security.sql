-- P2/17 durable semantic generations. These are private security state, never package,
-- import, history-revert or public record attributes. RLS remains ordinary forced tenant RLS.
CREATE TABLE identity_tenant_security (
 tenant_id uuid PRIMARY KEY REFERENCES tenant(id) ON DELETE RESTRICT,
 incarnation uuid NOT NULL DEFAULT gen_random_uuid(),
 revision bigint NOT NULL DEFAULT 1 CHECK(revision > 0),
 tenant_epoch bigint NOT NULL DEFAULT 1 CHECK(tenant_epoch > 0),
 created_at timestamptz NOT NULL DEFAULT now(),
 revision_xid xid8, tenant_xid xid8
);
CREATE TABLE identity_user_security (
 tenant_id uuid NOT NULL REFERENCES tenant(id) ON DELETE RESTRICT,
 user_id uuid NOT NULL,
 user_epoch bigint NOT NULL DEFAULT 1 CHECK(user_epoch > 0),
 grant_epoch bigint NOT NULL DEFAULT 1 CHECK(grant_epoch > 0),
 created_at timestamptz NOT NULL DEFAULT now(),
 user_xid xid8, grant_xid xid8,
 PRIMARY KEY(tenant_id,user_id)
);
CREATE TABLE identity_profile_security (
 tenant_id uuid NOT NULL REFERENCES tenant(id) ON DELETE RESTRICT,
 profile_id uuid NOT NULL,
 profile_epoch bigint NOT NULL DEFAULT 1 CHECK(profile_epoch > 0),
 created_at timestamptz NOT NULL DEFAULT now(),
 last_xid xid8,
 PRIMARY KEY(tenant_id,profile_id)
);
CREATE TABLE identity_creation_receipt (
 id uuid PRIMARY KEY,
 tenant_id uuid NOT NULL REFERENCES tenant(id) ON DELETE RESTRICT,
 user_id uuid NOT NULL,
 subject_generation text NOT NULL CHECK(char_length(subject_generation)=130 AND subject_generation ~ '^[A-Za-z0-9_-]+$'),
 origin text NOT NULL CHECK(origin IN ('RUNTIME_USER','RUNTIME_FIRST_ADMIN')),
 initiator jsonb NOT NULL CHECK(jsonb_typeof(initiator)='object'),
 created_at timestamptz NOT NULL DEFAULT now(),
 UNIQUE(tenant_id,id), UNIQUE(tenant_id,user_id)
);
CREATE FUNCTION kn_identity_creation_immutable() RETURNS trigger LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
BEGIN RAISE EXCEPTION 'identity creation receipt is immutable'; END $$;
CREATE TRIGGER identity_creation_immutable BEFORE UPDATE OR DELETE ON identity_creation_receipt
 FOR EACH ROW EXECUTE FUNCTION kn_identity_creation_immutable();
DO $$
DECLARE tab text;
BEGIN
 FOREACH tab IN ARRAY ARRAY['identity_tenant_security','identity_user_security','identity_profile_security','identity_creation_receipt'] LOOP
  EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', tab);
  EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', tab);
  EXECUTE format('CREATE POLICY tenant_isolation ON %I FOR ALL USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()), NULLIF(current_setting(''app.current_tenant_id'',true),'''')::uuid)) WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()), NULLIF(current_setting(''app.current_tenant_id'',true),'''')::uuid))',tab);
 END LOOP;
END $$;
INSERT INTO identity_tenant_security(tenant_id) SELECT id FROM tenant;
INSERT INTO identity_user_security(tenant_id,user_id) SELECT tenant_id,id FROM platform_user;
INSERT INTO identity_profile_security(tenant_id,profile_id) SELECT tenant_id,id FROM profile;

-- Assert the early SDK exclusive guard without acquiring a lock after a source row lock.
-- Hash collisions only serialize tenants; SDK proof maps separately retain tenant identity.
CREATE FUNCTION kn_identity_require_guard(t uuid) RETURNS void LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
DECLARE raw bytea; k bigint; i integer;
BEGIN
 -- A PostgreSQL superuser already owns trigger/RLS bypass; used by quiescent migration
 -- and test fixture setup only. Runtime app/kn_platform roles are never superusers.
 IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname=session_user AND rolsuper) THEN RETURN; END IF;
 raw:=uuid_send(t); k:=0;
 FOR i IN 0..3 LOOP
  k:=k # (get_byte(raw,i*4)::bigint*16777216 + get_byte(raw,i*4+1)::bigint*65536 +
           get_byte(raw,i*4+2)::bigint*256 + get_byte(raw,i*4+3)::bigint);
 END LOOP;
 IF NOT EXISTS(SELECT 1 FROM pg_locks WHERE locktype='advisory' AND pid=pg_backend_pid()
   AND classid=1802400621::oid AND objid=k::oid AND objsubid=2 AND granted AND mode='ExclusiveLock') THEN
  RAISE EXCEPTION 'identity security write requires an early exclusive metadata guard';
 END IF;
END $$;

-- Effective-admin changing writers must enter the global guard before source rows too.
-- Asserting, rather than acquiring here, prevents a late metadata/global lock inversion.
CREATE FUNCTION kn_identity_require_admin_guard() RETURNS void LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
BEGIN
 IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname=session_user AND rolsuper) THEN RETURN; END IF;
 IF NOT EXISTS(SELECT 1 FROM pg_locks WHERE locktype='advisory' AND pid=pg_backend_pid()
  AND classid=1802395489::oid AND objid=1684892014::oid AND objsubid=1 AND granted AND mode='ExclusiveLock') THEN
  RAISE EXCEPTION 'effective administrator write requires early last-admin guard';
 END IF;
END $$;

-- Once/transaction is deduplication, never an ordering stamp. Missing state is an error;
-- bigint overflow aborts the entire source write and outbox. Tombstones are never deleted.
CREATE FUNCTION kn_identity_coordination_bump(t uuid) RETURNS void LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
BEGIN
 PERFORM kn_identity_require_guard(t);
 UPDATE identity_tenant_security SET revision=revision+1,revision_xid=pg_current_xact_id()
 WHERE tenant_id=t AND revision_xid IS DISTINCT FROM pg_current_xact_id();
 IF NOT EXISTS(SELECT 1 FROM identity_tenant_security WHERE tenant_id=t) THEN
  RAISE EXCEPTION 'identity security tenant is not initialized';
 END IF;
END $$;
CREATE FUNCTION kn_identity_profile_bump(t uuid,p uuid) RETURNS void LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
BEGIN
 PERFORM kn_identity_require_guard(t);
 UPDATE identity_profile_security SET profile_epoch=profile_epoch+1,last_xid=pg_current_xact_id()
 WHERE tenant_id=t AND profile_id=p AND last_xid IS DISTINCT FROM pg_current_xact_id();
 IF NOT EXISTS(SELECT 1 FROM identity_profile_security WHERE tenant_id=t AND profile_id=p) THEN
  RAISE EXCEPTION 'identity security profile is not initialized';
 END IF;
 PERFORM kn_identity_coordination_bump(t);
END $$;
CREATE FUNCTION kn_identity_tenant_change() RETURNS trigger LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
BEGIN
 IF TG_OP='INSERT' THEN
  PERFORM kn_identity_require_guard(NEW.id);
  INSERT INTO identity_tenant_security(tenant_id) VALUES(NEW.id);
 ELSIF ROW(NEW.status,NEW.slug) IS DISTINCT FROM ROW(OLD.status,OLD.slug) THEN
  IF OLD.status='ACTIVE' AND NEW.status<>'ACTIVE' THEN PERFORM kn_identity_require_admin_guard(); END IF;
  UPDATE identity_tenant_security SET tenant_epoch=tenant_epoch+1,tenant_xid=pg_current_xact_id()
  WHERE tenant_id=NEW.id AND tenant_xid IS DISTINCT FROM pg_current_xact_id();
  PERFORM kn_identity_coordination_bump(NEW.id);
 END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER tenant_identity_security AFTER INSERT OR UPDATE ON tenant
 FOR EACH ROW EXECUTE FUNCTION kn_identity_tenant_change();
CREATE FUNCTION kn_identity_user_change() RETURNS trigger LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
BEGIN
 IF TG_OP='INSERT' THEN
  PERFORM kn_identity_require_guard(NEW.tenant_id);
  INSERT INTO identity_user_security(tenant_id,user_id) VALUES(NEW.tenant_id,NEW.id);
 ELSIF ROW(NEW.status,NEW.profile_id,NEW.user_type,NEW.email,NEW.username,NEW.first_name,NEW.last_name)
       IS NOT DISTINCT FROM ROW(OLD.status,OLD.profile_id,OLD.user_type,OLD.email,OLD.username,OLD.first_name,OLD.last_name) THEN
  RETURN NEW;
 ELSE
  IF OLD.status='ACTIVE' AND (NEW.status<>'ACTIVE' OR NEW.user_type IS DISTINCT FROM OLD.user_type OR NEW.profile_id IS DISTINCT FROM OLD.profile_id) THEN PERFORM kn_identity_require_admin_guard(); END IF;
  UPDATE identity_user_security SET user_epoch=user_epoch+1,user_xid=pg_current_xact_id()
  WHERE tenant_id=NEW.tenant_id AND user_id=NEW.id AND user_xid IS DISTINCT FROM pg_current_xact_id();
  IF NOT FOUND AND NOT EXISTS(SELECT 1 FROM identity_user_security WHERE tenant_id=NEW.tenant_id AND user_id=NEW.id) THEN
   RAISE EXCEPTION 'identity security user is not initialized';
  END IF;
 END IF;
 PERFORM kn_identity_coordination_bump(NEW.tenant_id);
 RETURN NEW;
END $$;
CREATE TRIGGER user_identity_security AFTER INSERT OR UPDATE ON platform_user
 FOR EACH ROW EXECUTE FUNCTION kn_identity_user_change();
CREATE FUNCTION kn_identity_profile_change() RETURNS trigger LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
BEGIN
 IF TG_OP='INSERT' THEN
  PERFORM kn_identity_require_guard(NEW.tenant_id);
  INSERT INTO identity_profile_security(tenant_id,profile_id) VALUES(NEW.tenant_id,NEW.id);
  PERFORM kn_identity_coordination_bump(NEW.tenant_id);
  RETURN NEW;
 ELSIF TG_OP='DELETE' THEN
  PERFORM kn_identity_require_admin_guard();
  PERFORM kn_identity_profile_bump(OLD.tenant_id,OLD.id);
  RETURN OLD;
 END IF;
 RETURN NEW; -- display-only profile fields do not change authority
END $$;
CREATE TRIGGER profile_identity_security AFTER INSERT OR DELETE ON profile
 FOR EACH ROW EXECUTE FUNCTION kn_identity_profile_change();
CREATE FUNCTION kn_identity_profile_grant_change() RETURNS trigger LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
BEGIN
 IF TG_TABLE_NAME='profile_system_permission' THEN
  IF (TG_OP<>'DELETE' AND NEW.permission_name='API_ACCESS') OR (TG_OP<>'INSERT' AND OLD.permission_name='API_ACCESS') THEN
   PERFORM kn_identity_require_admin_guard();
  END IF;
 END IF;
 IF TG_OP='DELETE' THEN
  PERFORM kn_identity_profile_bump(OLD.tenant_id,OLD.profile_id); RETURN OLD;
 ELSIF TG_OP='UPDATE' THEN
  IF (to_jsonb(NEW)-ARRAY['created_at','created_by','updated_at','updated_by']) =
     (to_jsonb(OLD)-ARRAY['created_at','created_by','updated_at','updated_by']) THEN RETURN NEW; END IF;
  IF OLD.profile_id IS DISTINCT FROM NEW.profile_id THEN
   PERFORM kn_identity_profile_bump(OLD.tenant_id,OLD.profile_id);
  END IF;
 END IF;
 PERFORM kn_identity_profile_bump(NEW.tenant_id,NEW.profile_id); RETURN NEW;
END $$;
CREATE TRIGGER system_grant_identity_security AFTER INSERT OR UPDATE OR DELETE ON profile_system_permission
 FOR EACH ROW EXECUTE FUNCTION kn_identity_profile_grant_change();
CREATE TRIGGER object_grant_identity_security AFTER INSERT OR UPDATE OR DELETE ON profile_object_permission
 FOR EACH ROW EXECUTE FUNCTION kn_identity_profile_grant_change();
CREATE TRIGGER field_grant_identity_security AFTER INSERT OR UPDATE OR DELETE ON profile_field_permission
 FOR EACH ROW EXECUTE FUNCTION kn_identity_profile_grant_change();
CREATE FUNCTION kn_identity_platform_grant_change() RETURNS trigger LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
BEGIN
 IF TG_OP='UPDATE' AND NEW.revoked_at IS NOT DISTINCT FROM OLD.revoked_at THEN RETURN NEW; END IF;
 PERFORM kn_identity_require_admin_guard();
 UPDATE identity_user_security SET grant_epoch=grant_epoch+1,grant_xid=pg_current_xact_id()
 WHERE tenant_id=NEW.grantee_tenant_id AND user_id=NEW.grantee_user_id AND grant_xid IS DISTINCT FROM pg_current_xact_id();
 IF NOT FOUND AND NOT EXISTS(SELECT 1 FROM identity_user_security WHERE tenant_id=NEW.grantee_tenant_id AND user_id=NEW.grantee_user_id) THEN
  RAISE EXCEPTION 'identity security grantee is not initialized';
 END IF;
 PERFORM kn_identity_coordination_bump(NEW.grantee_tenant_id); RETURN NEW;
END $$;
CREATE TRIGGER platform_grant_identity_security AFTER INSERT OR UPDATE ON platform_admin
 FOR EACH ROW EXECUTE FUNCTION kn_identity_platform_grant_change();
CREATE FUNCTION kn_identity_permission_change() RETURNS trigger LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
DECLARE t uuid;
BEGIN
 IF TG_OP='UPDATE' AND ROW(NEW.name,NEW.platform_only,NEW.data_actions) IS NOT DISTINCT FROM
                       ROW(OLD.name,OLD.platform_only,OLD.data_actions) THEN RETURN NEW; END IF;
 IF (TG_OP<>'DELETE' AND NEW.name='API_ACCESS') OR (TG_OP<>'INSERT' AND OLD.name='API_ACCESS') THEN
  IF TG_OP<>'INSERT' THEN PERFORM kn_identity_require_admin_guard(); END IF;
 END IF;
 t:=CASE WHEN TG_OP='DELETE' THEN OLD.tenant_id ELSE NEW.tenant_id END;
 UPDATE identity_tenant_security SET tenant_epoch=tenant_epoch+1,tenant_xid=pg_current_xact_id()
 WHERE tenant_id=t AND tenant_xid IS DISTINCT FROM pg_current_xact_id();
 PERFORM kn_identity_coordination_bump(t);
 RETURN CASE WHEN TG_OP='DELETE' THEN OLD ELSE NEW END;
END $$;
CREATE TRIGGER permission_identity_security AFTER INSERT OR UPDATE OR DELETE ON permission
 FOR EACH ROW EXECUTE FUNCTION kn_identity_permission_change();
