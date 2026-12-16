-- Kelta Next core schema 0340 (kn-dev spec p10/17 R1, R10, R16, R24, R28, R33): analytics extraction.
-- `analytics_schema` is the `analytics-schemas` config type. `analytics_schema_applied` stores the
-- applied contract of each (name, version) (R28). `analytics_schema_change` is the source of every
-- published schema's `_schema_changes` view (R33). `record_tombstone` is one row per hard delete,
-- written in the delete's own transaction (R16; it holds no value, and is not p10/08's
-- `erasure_tombstone`). `analytics_key` holds the pre-padded HMAC keys of the `hash` redaction
-- (R10), readable by `kn_platform` only. `analytics_grant` is the platform's grant of a database
-- login to one tenant's published schemas (R24); it is no tenant's table.
CREATE TABLE analytics_schema (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (name ~ '^[a-z][a-z0-9_]{0,39}$'),
    version integer NOT NULL CHECK (version >= 1),
    display_name text,
    description text,
    status text NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'deprecated', 'retired', 'applying', 'blocked')),
    supersedes integer CHECK (supersedes IS NULL OR supersedes >= 1),
    sunset_at date,
    views jsonb NOT NULL DEFAULT '[]'::jsonb,
    policy jsonb NOT NULL DEFAULT '{}'::jsonb,
    drift text NOT NULL DEFAULT 'NONE' CHECK (drift IN ('NONE', 'MISSING_VIEW', 'DEFINITION_CHANGED', 'ORPHAN_OBJECT', 'BLOCKED_COLUMN')),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    last_change_at timestamptz,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name, version)
);
ALTER TABLE analytics_schema ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY analytics_schema FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON analytics_schema FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

CREATE TABLE analytics_schema_applied (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    org_node_id uuid NOT NULL,
    name text NOT NULL,
    version integer NOT NULL,
    schema_name text NOT NULL,
    contract jsonb NOT NULL,
    contract_sha256 text NOT NULL,
    applied_at timestamptz NOT NULL DEFAULT now(),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name, version)
);
CREATE INDEX no_analytics_schema_applied ON analytics_schema_applied (tenant_id, org_node_id, created_at, id);
ALTER TABLE analytics_schema_applied ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY analytics_schema_applied FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON analytics_schema_applied FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
CREATE POLICY org_node_reach ON public.analytics_schema_applied AS RESTRICTIVE FOR ALL TO SESSION_USER
    USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)))
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_insert ON public.analytics_schema_applied AS RESTRICTIVE FOR INSERT TO kn_org_root
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_update ON public.analytics_schema_applied AS RESTRICTIVE FOR UPDATE TO kn_org_root
    USING (true) WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));

CREATE TABLE analytics_schema_change (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    org_node_id uuid NOT NULL,
    schema_name text NOT NULL,
    at timestamptz NOT NULL DEFAULT now(),
    kind text NOT NULL CHECK (kind IN ('view_added', 'column_added', 'deprecated', 'sunset_set', 'retired', 'redaction_tightened', 'blocked_column')),
    view_name text,
    column_name text,
    detail text,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id)
);
CREATE INDEX analytics_schema_change_schema ON analytics_schema_change (tenant_id, schema_name, at, id);
CREATE INDEX no_analytics_schema_change ON analytics_schema_change (tenant_id, org_node_id, created_at, id);
ALTER TABLE analytics_schema_change ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY analytics_schema_change FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON analytics_schema_change FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
CREATE POLICY org_node_reach ON public.analytics_schema_change AS RESTRICTIVE FOR ALL TO SESSION_USER
    USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)))
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_insert ON public.analytics_schema_change AS RESTRICTIVE FOR INSERT TO kn_org_root
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_update ON public.analytics_schema_change AS RESTRICTIVE FOR UPDATE TO kn_org_root
    USING (true) WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));

-- One row per hard delete (R16): ids and times, never a value. `node_id` is the record's node, for
-- a node-scoped grant's subtree; the table is read only by published views and core's own prune.
CREATE TABLE record_tombstone (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    collection text NOT NULL,
    record_id uuid NOT NULL,
    node_id uuid,
    deleted_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    deleted_by uuid,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id)
);
CREATE INDEX record_tombstone_cursor ON record_tombstone (tenant_id, collection, deleted_at, id);
CREATE INDEX record_tombstone_age ON record_tombstone (tenant_id, deleted_at, id);
ALTER TABLE record_tombstone ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY record_tombstone FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON record_tombstone FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

-- The `hash` redaction's keys (R10): the HMAC-SHA-256 key of a (tenant, declaration), stored as its
-- two padded halves so the function needs no loop. Only kn_platform reads it; no other role holds a
-- privilege, which is revoked below from the migrating login and the root role.
CREATE TABLE analytics_key (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    org_node_id uuid NOT NULL,
    declaration text NOT NULL,
    ipad bytea NOT NULL CHECK (length(ipad) = 64),
    opad bytea NOT NULL CHECK (length(opad) = 64),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, declaration)
);
CREATE INDEX no_analytics_key ON analytics_key (tenant_id, org_node_id, created_at, id);
ALTER TABLE analytics_key ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY analytics_key FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON analytics_key FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
CREATE POLICY org_node_reach ON public.analytics_key AS RESTRICTIVE FOR ALL TO SESSION_USER
    USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)))
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_insert ON public.analytics_key AS RESTRICTIVE FOR INSERT TO kn_org_root
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_update ON public.analytics_key AS RESTRICTIVE FOR UPDATE TO kn_org_root
    USING (true) WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
DO $$ BEGIN
    EXECUTE format('REVOKE ALL ON analytics_key FROM PUBLIC, %I, kn_org_root', session_user);
END $$;

-- The three tenant tables above sit at the tenant's root node (its id is the tenant's, spec p9/01); their
-- reach policies are rewritten to kn-db's `policy::tree_policies(Node { up: false })` text, as migration
-- 0302 does for the packaged `node` tables.
DO $reach$
DECLARE
 t text;
 reach_using constant text := $q$(org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)) OR org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c JOIN public.org_assignment_node x ON x.tenant_id = c.tenant_id AND x.node_id = c.ancestor_id WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND x.assignment_id = (SELECT NULLIF(current_setting('app.current_org_assignment', true), '')::uuid) AND (x.expires_at IS NULL OR x.expires_at > now()) AND NOT EXISTS (SELECT 1 FROM public.org_node_closure k JOIN public.org_node s ON s.tenant_id = k.tenant_id AND s.id = k.ancestor_id WHERE k.tenant_id = c.tenant_id AND k.descendant_id = x.node_id AND s.status = 'SUSPENDED')))$q$;
 reach_check constant text := $q$(EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id) OR org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c JOIN public.org_assignment_node x ON x.tenant_id = c.tenant_id AND x.node_id = c.ancestor_id WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND x.assignment_id = (SELECT NULLIF(current_setting('app.current_org_assignment', true), '')::uuid) AND x.access = 'write' AND (x.expires_at IS NULL OR x.expires_at > now()) AND NOT EXISTS (SELECT 1 FROM public.org_node_closure k JOIN public.org_node s ON s.tenant_id = k.tenant_id AND s.id = k.ancestor_id WHERE k.tenant_id = c.tenant_id AND k.descendant_id = x.node_id AND s.status = 'SUSPENDED')))$q$;
 write_using constant text := $q$(org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)) OR org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c JOIN public.org_assignment_node x ON x.tenant_id = c.tenant_id AND x.node_id = c.ancestor_id WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND x.assignment_id = (SELECT NULLIF(current_setting('app.current_org_assignment', true), '')::uuid) AND x.access = 'write' AND (x.expires_at IS NULL OR x.expires_at > now()) AND NOT EXISTS (SELECT 1 FROM public.org_node_closure k JOIN public.org_node s ON s.tenant_id = k.tenant_id AND s.id = k.ancestor_id WHERE k.tenant_id = c.tenant_id AND k.descendant_id = x.node_id AND s.status = 'SUSPENDED')))$q$;
BEGIN
 FOREACH t IN ARRAY ARRAY['analytics_schema_applied', 'analytics_schema_change', 'analytics_key'] LOOP
  EXECUTE format('ALTER POLICY org_node_reach ON public.%I USING (%s) WITH CHECK (%s)', t, reach_using, reach_check);
  EXECUTE format('CREATE POLICY org_node_reach_update ON public.%I AS RESTRICTIVE FOR UPDATE TO SESSION_USER USING (%s)', t, write_using);
  EXECUTE format('CREATE POLICY org_node_reach_delete ON public.%I AS RESTRICTIVE FOR DELETE TO SESSION_USER USING (%s)', t, write_using);
 END LOOP;
END $reach$;

-- R10: the keyed pseudonym. SECURITY DEFINER (owner kn_platform, which bypasses the table's RLS),
-- EXECUTE for kn_platform only: a published view owned by kn_platform calls it, a reader cannot.
CREATE FUNCTION kn_analytics_hash(tenant uuid, declaration text, value text) RETURNS text
    LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, public
    AS $$
        SELECT encode(sha256(k.opad || sha256(k.ipad || convert_to(value, 'UTF8'))), 'hex')
          FROM public.analytics_key k
         WHERE k.tenant_id = kn_analytics_hash.tenant AND k.declaration = kn_analytics_hash.declaration
    $$;
REVOKE ALL ON FUNCTION kn_analytics_hash(uuid, text, text) FROM PUBLIC;
DO $$ BEGIN
    EXECUTE format('REVOKE ALL ON FUNCTION kn_analytics_hash(uuid, text, text) FROM %I, kn_org_root', session_user);
END $$;

-- R10: the key of a (tenant, declaration), made inside the database from the server's random source
-- (two v4 uuids) and never returned: HMAC-SHA-256's ipad and opad halves of a 32-byte key. Run by
-- the DDL session (kn_platform) when a declaration with a `hash` column is applied; idempotent.
CREATE FUNCTION kn_analytics_ensure_key(p_tenant uuid, p_declaration text) RETURNS void
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public
    AS $$
DECLARE
    k bytea := uuid_send(gen_random_uuid()) || uuid_send(gen_random_uuid());
    ipad bytea := ''::bytea;
    opad bytea := ''::bytea;
BEGIN
    IF EXISTS (SELECT 1 FROM public.analytics_key WHERE tenant_id = p_tenant AND declaration = p_declaration) THEN
        RETURN;
    END IF;
    FOR i IN 0..31 LOOP
        ipad := ipad || set_byte('\x00'::bytea, 0, get_byte(k, i) # 54);
        opad := opad || set_byte('\x00'::bytea, 0, get_byte(k, i) # 92);
    END LOOP;
    FOR i IN 32..63 LOOP
        ipad := ipad || '\x36'::bytea;
        opad := opad || '\x5c'::bytea;
    END LOOP;
    -- A tenant's root node has the tenant's id (spec p9/01).
    INSERT INTO public.analytics_key (id, tenant_id, org_node_id, declaration, ipad, opad, updated_at)
    VALUES (gen_random_uuid(), p_tenant, p_tenant, p_declaration, ipad, opad, clock_timestamp())
    ON CONFLICT (tenant_id, declaration) DO NOTHING;
END
$$;
REVOKE ALL ON FUNCTION kn_analytics_ensure_key(uuid, text) FROM PUBLIC;
DO $$ BEGIN
    EXECUTE format('REVOKE ALL ON FUNCTION kn_analytics_ensure_key(uuid, text) FROM %I, kn_org_root', session_user);
END $$;

-- R24: a platform grant of a database login to one tenant's published schemas. No tenant_id
-- column: it is the platform's table, written in a labelled PlatformTx, in no tenant's tree.
CREATE TABLE analytics_grant (
    id uuid PRIMARY KEY,
    tenant uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    role text NOT NULL CHECK (role ~ '^[a-z_][a-z0-9_]{0,62}$'),
    declarations text[] NOT NULL DEFAULT '{}',
    org_node uuid,
    expires_at timestamptz,
    note text,
    state text NOT NULL DEFAULT 'GRANTED' CHECK (state IN ('GRANTED', 'UNMANAGED', 'EXPIRED')),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (role, tenant, org_node)
);
CREATE INDEX analytics_grant_tenant ON analytics_grant (tenant, id);
ALTER TABLE analytics_grant ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY analytics_grant FORCE ROW LEVEL SECURITY;
-- The table has no policy, as a platform table has none. A tenant's own transaction reads (never
-- writes) the grants that name it, so applying a declaration grants the logins already approved
-- (R24), through this function: owner kn_platform, which bypasses the table's RLS, pinned to the
-- transaction's tenant exactly as a tenant policy would pin it. The platform's routes run as
-- kn_platform and read the table itself.
CREATE FUNCTION kn_analytics_grants() RETURNS SETOF analytics_grant
    LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, public
    AS $$
        SELECT g.* FROM public.analytics_grant g
         WHERE g.tenant = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    $$;
