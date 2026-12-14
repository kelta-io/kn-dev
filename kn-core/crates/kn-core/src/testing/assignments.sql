-- Test databases only (kn-dev spec p9/02): run once on the migrated template, as the superuser, in
-- the schema `kn_test` (outside every catalog check).
--
-- 1. A user's first root assignment written by `core_org_tree::assignments::write_root` (R3: a
--    users write of `profileId`, the migrate step) takes the id kn-service's `TestSigner` signs by
--    default (`testing::default_binding`: the user's id with its last 48 bits XOR a55aa55aa55a),
--    so a test signs in as any user without reading its assignment; `write_root` reads the id
--    back. A pipeline insert (its statement is the store's), a re-created root (the user had one
--    before in this database) and every non-root row keep their own id.
-- 2. `kn_test.root_profile(tenant, user, profile)`: a fixture's "set this user's profile" (C2: the
--    column is the root assignment's projection). With a root node (made here when the tenant has
--    the `root` type but no root) it writes the root assignment, with the default id when it
--    creates one; a null profile removes it. A tenant without the `root` type (a bare fixture
--    tenant) gets only the projection.

CREATE SCHEMA kn_test;
GRANT USAGE ON SCHEMA kn_test TO PUBLIC;

CREATE FUNCTION kn_test.default_assignment_id(u uuid) RETURNS uuid LANGUAGE sql IMMUTABLE
    SET search_path = pg_catalog, public AS $$
 SELECT (substr(replace(u::text, '-', ''), 1, 20)
   || lpad(to_hex(('x' || lpad(substr(replace(u::text, '-', ''), 21, 12), 16, '0'))::bit(64)::bigint
   # x'0000a55aa55aa55a'::bit(64)::bigint), 12, '0'))::uuid
$$;

CREATE TABLE kn_test.root_assignment_seen (
    tenant uuid NOT NULL,
    holder uuid NOT NULL,
    PRIMARY KEY (tenant, holder)
);
GRANT SELECT, INSERT ON kn_test.root_assignment_seen TO PUBLIC;

CREATE FUNCTION kn_test.root_assignment_id() RETURNS trigger LANGUAGE plpgsql
    SET search_path = pg_catalog, public AS $$
BEGIN
 IF NEW.org_node_id <> NEW.tenant_id
    OR current_query() NOT LIKE '%INSERT INTO org_assignment (id, tenant_id, user_id, org_node_id, profile_id,%' THEN
  RETURN NEW;
 END IF;
 INSERT INTO kn_test.root_assignment_seen VALUES (NEW.tenant_id, NEW.user_id) ON CONFLICT DO NOTHING;
 IF NOT FOUND THEN
  RETURN NEW;
 END IF;
 NEW.id := kn_test.default_assignment_id(NEW.user_id);
 RETURN NEW;
END $$;
CREATE TRIGGER aa_kn_test_root_assignment_id BEFORE INSERT ON org_assignment
    FOR EACH ROW EXECUTE FUNCTION kn_test.root_assignment_id();

CREATE FUNCTION kn_test.root_profile(t uuid, u uuid, p uuid) RETURNS void LANGUAGE plpgsql
    SET search_path = pg_catalog, public AS $$
BEGIN
 IF NOT EXISTS (SELECT 1 FROM org_node WHERE tenant_id = t AND id = t)
    AND EXISTS (SELECT 1 FROM org_node_type WHERE tenant_id = t AND name = 'root') THEN
  INSERT INTO org_node (id, tenant_id, parent_id, name, node_type, status)
   SELECT t, t, NULL, name, 'root', 'ACTIVE' FROM tenant WHERE id = t;
  INSERT INTO org_node_closure (tenant_id, ancestor_id, descendant_id, depth) VALUES (t, t, t, 0);
 END IF;
 IF NOT EXISTS (SELECT 1 FROM org_node WHERE tenant_id = t AND id = t) THEN
  PERFORM set_config('kn.profile_projection', 'on', true);
  UPDATE platform_user SET profile_id = p WHERE tenant_id = t AND id = u;
  PERFORM set_config('kn.profile_projection', '', true);
  RETURN;
 END IF;
 IF p IS NULL THEN
  DELETE FROM org_assignment WHERE tenant_id = t AND user_id = u AND org_node_id = t;
  RETURN;
 END IF;
 INSERT INTO kn_test.root_assignment_seen VALUES (t, u) ON CONFLICT DO NOTHING;
 INSERT INTO org_assignment (id, tenant_id, user_id, org_node_id, profile_id)
  VALUES (kn_test.default_assignment_id(u), t, u, t, p)
  ON CONFLICT (tenant_id, user_id, org_node_id) DO UPDATE SET profile_id = EXCLUDED.profile_id, updated_at = now();
END $$;
GRANT EXECUTE ON FUNCTION kn_test.root_profile(uuid, uuid, uuid) TO PUBLIC;
GRANT EXECUTE ON FUNCTION kn_test.default_assignment_id(uuid) TO PUBLIC;

-- 3. `kn_test.pre_slice(tenant)`: the tenant as it was before kn-dev spec p9/02: no assignment,
--    PATs without a binding, every user's `profile_id` kept. Triggers off for the one statement
--    set, as a restore would load the rows.
CREATE FUNCTION kn_test.pre_slice(t uuid) RETURNS void LANGUAGE plpgsql
    SET search_path = pg_catalog, public AS $$
BEGIN
 PERFORM set_config('session_replication_role', 'replica', true);
 DELETE FROM org_assignment WHERE tenant_id = t;
 UPDATE personal_access_token SET org_assignment_id = NULL, org_node_id = NULL WHERE tenant_id = t;
 PERFORM set_config('session_replication_role', 'origin', true);
 DELETE FROM kn_test.root_assignment_seen WHERE tenant = t;
END $$;

-- 4. `kn_test.raw_profile(tenant, user, profile)`: `profile_id` written as a restore would, with
--    no assignment.
CREATE FUNCTION kn_test.raw_profile(t uuid, u uuid, p uuid) RETURNS void LANGUAGE plpgsql
    SET search_path = pg_catalog, public AS $$
BEGIN
 PERFORM set_config('session_replication_role', 'replica', true);
 UPDATE platform_user SET profile_id = p WHERE tenant_id = t AND id = u;
 PERFORM set_config('session_replication_role', 'origin', true);
END $$;
