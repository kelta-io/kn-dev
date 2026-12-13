-- Kelta Next core schema 0130 (kn-dev spec p9/02, assignments and tokens): a user's assignments.
--
-- `org_assignment` is the `org-assignments` data collection: a user, a node of the tenant's org
-- tree and the profile the user holds there (R1). One per user per node; the user and the node
-- never change (C5, also refused here). Its `access_cutoff_at` is stamped when its status becomes
-- `SUSPENDED` and never cleared (R34), as is `org_node.access_cutoff_at`.
--
-- `platform_user.profile_id` becomes the projection of the user's root assignment (the one at the
-- root node, whose id is the tenant's): written only by `org_assignment_project()`, which sets the
-- transaction-local flag `kn.profile_projection` around its write. A write of the column without
-- the flag that changes it, or an insert with a value, is refused (C2): every creation path
-- inserts the user with `profile_id` null, then its root assignment.
--
-- Every write of an assignment bumps its user's `user_epoch` (R9, migration 0020); a root row's
-- projection fires `user_identity_security` as a users write does. A delegation profile is held
-- by no assignment, and a service profile only by its SERVICE user's root assignment (moved here
-- from `platform_user`, R2).
--
-- A personal access token is bound to an assignment (R24): its id and its node, no foreign key
-- (a removed assignment's tokens are revoked and keep the id).
--
-- This migration writes no rows: the post-migrate step `create-root-assignments` gives every
-- user with a profile its root assignment, once `create-org-tree-roots` gave every tenant a root.

CREATE TABLE org_assignment (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    user_id uuid NOT NULL,
    org_node_id uuid NOT NULL,
    profile_id uuid NOT NULL,
    status text NOT NULL DEFAULT 'ACTIVE' CHECK (status IN ('ACTIVE', 'SUSPENDED')),
    access_cutoff_at timestamptz,
    last_used_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    CONSTRAINT org_assignment_tenant_id_user_id_org_node_id_key UNIQUE (tenant_id, user_id, org_node_id),
    FOREIGN KEY (tenant_id, user_id) REFERENCES platform_user (tenant_id, id),
    FOREIGN KEY (tenant_id, org_node_id) REFERENCES org_node (tenant_id, id),
    FOREIGN KEY (tenant_id, profile_id) REFERENCES profile (tenant_id, id)
);
CREATE INDEX org_assignment_created ON org_assignment (tenant_id, created_at DESC, id DESC);
CREATE INDEX ix_org_assignment_node ON org_assignment (tenant_id, org_node_id);
CREATE INDEX ix_org_assignment_profile ON org_assignment (tenant_id, profile_id);

ALTER TABLE org_assignment ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY org_assignment FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON org_assignment FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

ALTER TABLE org_node ADD COLUMN access_cutoff_at timestamptz;

ALTER TABLE personal_access_token
    ADD COLUMN org_assignment_id uuid,
    ADD COLUMN org_node_id uuid;
CREATE INDEX ix_personal_access_token_assignment ON personal_access_token (tenant_id, org_assignment_id)
    WHERE revoked_at IS NULL;
CREATE INDEX ix_personal_access_token_node ON personal_access_token (tenant_id, org_node_id)
    WHERE revoked_at IS NULL;

-- R34: the cutoff of a suspension, at the write's clock (never earlier than the transaction's
-- start, so a credential bound while the write ran is at or before it); never cleared. C5: the
-- user and the node of an assignment never change.
CREATE FUNCTION kn_org_assignment_before() RETURNS trigger LANGUAGE plpgsql
    SET search_path = pg_catalog, public AS $$
BEGIN
 IF TG_OP = 'UPDATE' THEN
  IF NEW.user_id IS DISTINCT FROM OLD.user_id OR NEW.org_node_id IS DISTINCT FROM OLD.org_node_id THEN
   RAISE EXCEPTION 'an assignment''s user and node never change' USING ERRCODE = 'check_violation';
  END IF;
  IF OLD.access_cutoff_at IS NOT NULL
     AND (NEW.access_cutoff_at IS NULL OR NEW.access_cutoff_at < OLD.access_cutoff_at) THEN
   NEW.access_cutoff_at := OLD.access_cutoff_at;
  END IF;
  IF NEW.status = 'SUSPENDED' AND OLD.status IS DISTINCT FROM 'SUSPENDED' THEN
   NEW.access_cutoff_at := clock_timestamp();
  END IF;
 ELSIF NEW.status = 'SUSPENDED' THEN
  NEW.access_cutoff_at := clock_timestamp();
 END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER org_assignment_before BEFORE INSERT OR UPDATE ON org_assignment
    FOR EACH ROW EXECUTE FUNCTION kn_org_assignment_before();

CREATE FUNCTION kn_org_node_cutoff() RETURNS trigger LANGUAGE plpgsql
    SET search_path = pg_catalog, public AS $$
BEGIN
 IF OLD.access_cutoff_at IS NOT NULL
    AND (NEW.access_cutoff_at IS NULL OR NEW.access_cutoff_at < OLD.access_cutoff_at) THEN
  NEW.access_cutoff_at := OLD.access_cutoff_at;
 END IF;
 IF NEW.status = 'SUSPENDED' AND OLD.status IS DISTINCT FROM 'SUSPENDED' THEN
  NEW.access_cutoff_at := clock_timestamp();
 END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER org_node_cutoff BEFORE UPDATE ON org_node
    FOR EACH ROW EXECUTE FUNCTION kn_org_node_cutoff();

-- C2: the projection of a root row onto `platform_user.profile_id`, the column's one writer; and
-- R9: every assignment write bumps its user's `user_epoch`. A root row's status change, delete or
-- profile change can move an effective administrator, so it needs the users write's early guard.
CREATE FUNCTION org_assignment_project() RETURNS trigger LANGUAGE plpgsql
    SET search_path = pg_catalog, public AS $$
DECLARE
 r org_assignment;
 root boolean;
 next_profile uuid;
BEGIN
 -- A use stamp (`last_used_at`, R11) or a write that changes no profile, status or cutoff
 -- changes no authority: it bumps no epoch and needs no guard, so a sign-in can record its use.
 IF TG_OP = 'UPDATE' AND NEW.profile_id IS NOT DISTINCT FROM OLD.profile_id
    AND NEW.status IS NOT DISTINCT FROM OLD.status
    AND NEW.access_cutoff_at IS NOT DISTINCT FROM OLD.access_cutoff_at THEN
  RETURN NULL;
 END IF;
 IF TG_OP = 'DELETE' THEN r := OLD; ELSE r := NEW; END IF;
 root := r.org_node_id = r.tenant_id;
 IF root THEN
  IF TG_OP = 'DELETE' OR (TG_OP = 'UPDATE' AND NEW.status IS DISTINCT FROM OLD.status) THEN
   PERFORM kn_identity_require_admin_guard();
  END IF;
  -- A root row that is not `ACTIVE` grants no tenant-wide authority: the projection reads null
 -- while it is suspended, so the last-administrator and lockout guards, which read the column,
 -- count only a live root assignment (R8).
 IF TG_OP = 'DELETE' OR NEW.status <> 'ACTIVE' THEN next_profile := NULL; ELSE next_profile := NEW.profile_id; END IF;
  PERFORM set_config('kn.profile_projection', 'on', true);
  UPDATE platform_user SET profile_id = next_profile
   WHERE tenant_id = r.tenant_id AND id = r.user_id AND profile_id IS DISTINCT FROM next_profile;
  PERFORM set_config('kn.profile_projection', '', true);
 END IF;
 UPDATE identity_user_security SET user_epoch = user_epoch + 1, user_xid = pg_current_xact_id()
  WHERE tenant_id = r.tenant_id AND user_id = r.user_id AND user_xid IS DISTINCT FROM pg_current_xact_id();
 IF NOT FOUND AND NOT EXISTS (
     SELECT 1 FROM identity_user_security WHERE tenant_id = r.tenant_id AND user_id = r.user_id) THEN
  RAISE EXCEPTION 'identity security user is not initialized';
 END IF;
 PERFORM kn_identity_coordination_bump(r.tenant_id);
 RETURN NULL;
END $$;
CREATE TRIGGER org_assignment_project AFTER INSERT OR UPDATE OR DELETE ON org_assignment
    FOR EACH ROW EXECUTE FUNCTION org_assignment_project();

-- C2: nothing but the projection writes `platform_user.profile_id`. A flag, not a trigger depth
-- test: another trigger's write runs at a depth too.
CREATE FUNCTION kn_platform_user_profile_projection() RETURNS trigger LANGUAGE plpgsql
    SET search_path = pg_catalog, public AS $$
BEGIN
 IF current_setting('kn.profile_projection', true) = 'on' THEN
  RETURN NEW;
 END IF;
 IF TG_OP = 'INSERT' AND NEW.profile_id IS NULL THEN
  RETURN NEW;
 END IF;
 IF TG_OP = 'UPDATE' AND NEW.profile_id IS NOT DISTINCT FROM OLD.profile_id THEN
  RETURN NEW;
 END IF;
 RAISE EXCEPTION 'platform_user.profile_id is the root assignment''s profile: write the org assignment';
END $$;
CREATE TRIGGER platform_user_profile_projection BEFORE INSERT OR UPDATE OF profile_id ON platform_user
    FOR EACH ROW EXECUTE FUNCTION kn_platform_user_profile_projection();

-- A user's first profile (null to a value) adds authority and never removes an effective
-- administrator, so it needs no early last-admin guard: a users create inserts the user with no
-- profile, then its root assignment, in a write that takes no administrator lock (C2).
CREATE OR REPLACE FUNCTION kn_identity_user_change() RETURNS trigger LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
BEGIN
 IF TG_OP='INSERT' THEN
  PERFORM kn_identity_require_guard(NEW.tenant_id);
  INSERT INTO identity_user_security(tenant_id,user_id) VALUES(NEW.tenant_id,NEW.id);
 ELSIF ROW(NEW.status,NEW.profile_id,NEW.user_type,NEW.email,NEW.username,NEW.first_name,NEW.last_name)
       IS NOT DISTINCT FROM ROW(OLD.status,OLD.profile_id,OLD.user_type,OLD.email,OLD.username,OLD.first_name,OLD.last_name) THEN
  RETURN NEW;
 ELSE
  IF OLD.status='ACTIVE' AND (NEW.status<>'ACTIVE' OR NEW.user_type IS DISTINCT FROM OLD.user_type
     OR (OLD.profile_id IS NOT NULL AND NEW.profile_id IS DISTINCT FROM OLD.profile_id)) THEN
   PERFORM kn_identity_require_admin_guard();
  END IF;
  UPDATE identity_user_security SET user_epoch=user_epoch+1,user_xid=pg_current_xact_id()
  WHERE tenant_id=NEW.tenant_id AND user_id=NEW.id AND user_xid IS DISTINCT FROM pg_current_xact_id();
  IF NOT FOUND AND NOT EXISTS(SELECT 1 FROM identity_user_security WHERE tenant_id=NEW.tenant_id AND user_id=NEW.id) THEN
   RAISE EXCEPTION 'identity security user is not initialized';
  END IF;
 END IF;
 PERFORM kn_identity_coordination_bump(NEW.tenant_id);
 RETURN NEW;
END $$;

-- Spec p5/01 C6, moved (R2): a delegation profile is held by no assignment, so by no user.
DROP TRIGGER platform_user_delegation_profile ON platform_user;
CREATE TRIGGER org_assignment_delegation_profile BEFORE INSERT OR UPDATE OF profile_id ON org_assignment
    FOR EACH ROW EXECUTE FUNCTION kn_delegation_profile_unheld();

-- Spec p4/02 C14, C15, moved (R2, R5): a service profile is held only by its SERVICE user, at the
-- root and by one assignment; a SERVICE user holds only its root assignment, with a service
-- profile.
CREATE FUNCTION kn_org_assignment_service_profile() RETURNS trigger LANGUAGE plpgsql
    SET search_path = pg_catalog, public AS $$
DECLARE
 service_user boolean;
 service_profile boolean;
BEGIN
 SELECT u.user_type = 'SERVICE' INTO service_user FROM platform_user u
  WHERE u.tenant_id = NEW.tenant_id AND u.id = NEW.user_id;
 SELECT p.service_principal INTO service_profile FROM profile p
  WHERE p.tenant_id = NEW.tenant_id AND p.id = NEW.profile_id;
 IF coalesce(service_user, false) AND (NEW.org_node_id <> NEW.tenant_id OR NOT coalesce(service_profile, false)) THEN
  RAISE EXCEPTION 'a service principal holds only its root assignment, with its service profile'
   USING ERRCODE = 'check_violation';
 END IF;
 IF coalesce(service_profile, false) AND (NOT coalesce(service_user, false) OR EXISTS (
     SELECT 1 FROM org_assignment a
     WHERE a.tenant_id = NEW.tenant_id AND a.profile_id = NEW.profile_id AND a.id <> NEW.id)) THEN
  RAISE EXCEPTION 'a service profile is held only by its service principal' USING ERRCODE = 'check_violation';
 END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER org_assignment_service_profile BEFORE INSERT OR UPDATE OF profile_id ON org_assignment
    FOR EACH ROW EXECUTE FUNCTION kn_org_assignment_service_profile();
