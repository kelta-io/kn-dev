-- Kn-dev spec p9/11: node quotas, node entitlements, the usage counters and their triggers.
--
-- `node_quota` (`node-quotas`, R1) is a config type: a cap per org node of a type it lists, read
-- from the node's override, its `node-entitlements` row or the quota's default (R3). `meter_table`
-- and `where_columns` are written by core at save (the collection's table and `where` mapped to
-- column names), so the meter's trigger reads columns without rendering a value into DDL (R9).
--
-- `node_entitlement` (`node-entitlements`, R14) holds one node's bought entitlements, written only
-- by the one module install that holds the write grant (`writableBy: modules`, R15).
--
-- `org_node_usage` (R9) holds each non-root node's direct usage per meter: `seats`,
-- `portal-seats` and `quota:<node_quota id>`. Only the triggers below and kn-db's
-- `DdlOp::RebuildNodeMeter` write it: no core Rust does (`scans::org_node_usage_has_no_rust_writer`).
--
-- `member_quota_usage` (Decided, Craig 2026-12-13, R34): each member quota's count per owner,
-- tenant-wide, kept by the same trigger as a `records` node quota, so a member quota counts an
-- owner's rows once at whatever node they sit and whatever the writer's binding.

CREATE TABLE node_quota (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (name ~ '^[a-z][a-z0-9-]{0,62}$'),
    label text NOT NULL CHECK (char_length(label) <= 200),
    meter text NOT NULL CHECK (meter IN ('records', 'seats', 'portal-seats', 'nodes')),
    collection text CHECK (char_length(collection) <= 100),
    where_filter jsonb,
    node_types jsonb NOT NULL CHECK (jsonb_typeof(node_types) = 'array'),
    entitlement text NOT NULL,
    -- A number from 0 to 1000000000, or JSON null / NULL for no limit.
    default_limit jsonb CHECK (default_limit IS NULL OR jsonb_typeof(default_limit) IN ('number', 'null')),
    message text CHECK (char_length(message) <= 500),
    active boolean NOT NULL DEFAULT true,
    -- Core's, at save: the counted table and `where` by column name (R1, R9).
    meter_table text,
    where_columns jsonb,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name),
    CONSTRAINT node_quota_collection_meter CHECK ((meter = 'records') = (collection IS NOT NULL))
);
CREATE INDEX node_quota_meter_table ON node_quota (tenant_id, meter_table) WHERE active AND meter = 'records';

ALTER TABLE node_quota ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY node_quota FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON node_quota FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

CREATE TABLE node_entitlement (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    node_id uuid NOT NULL,
    "values" jsonb NOT NULL,
    plan_code text CHECK (char_length(plan_code) <= 64),
    source text CHECK (source IN ('subscription', 'pass')),
    subscription_status text CHECK (char_length(subscription_status) <= 32),
    valid_until timestamptz,
    provider text CHECK (char_length(provider) <= 100),
    computed_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    CONSTRAINT node_entitlement_tenant_id_node_id_key UNIQUE (tenant_id, node_id),
    FOREIGN KEY (tenant_id, node_id) REFERENCES org_node (tenant_id, id) ON DELETE CASCADE
);

ALTER TABLE node_entitlement ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY node_entitlement FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON node_entitlement FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

-- R13: a node's own overrides of its caps.
ALTER TABLE org_node ADD COLUMN entitlement_overrides jsonb
    CHECK (entitlement_overrides IS NULL OR jsonb_typeof(entitlement_overrides) = 'object');

CREATE TABLE org_node_usage (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    org_node_id uuid NOT NULL,
    meter text NOT NULL CHECK (char_length(meter) <= 64),
    used bigint NOT NULL CHECK (used >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL,
    UNIQUE (tenant_id, id),
    CONSTRAINT org_node_usage_meter_key UNIQUE (tenant_id, org_node_id, meter),
    FOREIGN KEY (tenant_id, org_node_id) REFERENCES org_node (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX org_node_usage_meter ON org_node_usage (tenant_id, meter);

ALTER TABLE org_node_usage ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY org_node_usage FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON org_node_usage FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

-- R34: member quotas read the owner's count from a counter, tenant-wide.
ALTER TABLE member_quota
    ADD COLUMN meter_table text,
    ADD COLUMN owner_column text,
    ADD COLUMN where_columns jsonb;
CREATE INDEX member_quota_meter_table ON member_quota (tenant_id, meter_table) WHERE active;

CREATE TABLE member_quota_usage (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    member_quota_id uuid NOT NULL,
    owner_id uuid NOT NULL,
    used bigint NOT NULL CHECK (used >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL,
    UNIQUE (tenant_id, id),
    CONSTRAINT member_quota_usage_owner_key UNIQUE (tenant_id, member_quota_id, owner_id),
    FOREIGN KEY (tenant_id, member_quota_id) REFERENCES member_quota (tenant_id, id) ON DELETE CASCADE
);

ALTER TABLE member_quota_usage ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY member_quota_usage FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON member_quota_usage FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

-- R27: the `flow-runs` meter counts a subtree's runs of the day.
CREATE INDEX flow_run_node_created ON flow_run (tenant_id, org_node_id, created_at);

-- Whether a row (as `to_jsonb`) matches a quota's column-mapped `where`: every listed column's
-- value is one of its values. No `where` matches every row.
CREATE FUNCTION public.kn_meter_matches(r jsonb, where_columns jsonb) RETURNS boolean
    LANGUAGE sql IMMUTABLE
    SET search_path = pg_catalog, pg_temp AS $$
    SELECT where_columns IS NULL
        OR jsonb_typeof(where_columns) <> 'object'
        OR NOT EXISTS (
            SELECT 1 FROM jsonb_each(where_columns) AS w(col, vals)
            WHERE NOT (w.vals @> jsonb_build_array(COALESCE(r -> w.col, 'null'::jsonb))))
$$;

-- R9: the meter of a user collection's table. Statement-level, installed by kn-db's
-- `DdlOp::AddNodeMeter` as three triggers (`kn_node_meter_ins`, `_upd`, `_del`), each with its
-- transition tables. It runs as the writer (SECURITY INVOKER): it reads only the statement's own
-- rows and the tenant's quota rows, and writes only the two counter tables, which carry no node.
-- No dynamic SQL: every table is named, schema-qualified. Deltas are summed per counter, zero
-- deltas and the root dropped, and applied in key order, clamped at zero.
CREATE FUNCTION public.kn_node_meter() RETURNS trigger
    LANGUAGE plpgsql SECURITY INVOKER
    SET search_path = pg_catalog, pg_temp AS $$
DECLARE
    v_tenant uuid := COALESCE(public.kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid);
    v_new jsonb := '[]'::jsonb;
    v_old jsonb := '[]'::jsonb;
    d record;
BEGIN
    IF v_tenant IS NULL THEN
        RETURN NULL;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM public.node_quota q
                   WHERE q.tenant_id = v_tenant AND q.meter_table = TG_TABLE_NAME AND q.active AND q.meter = 'records')
       AND NOT EXISTS (SELECT 1 FROM public.member_quota q
                   WHERE q.tenant_id = v_tenant AND q.meter_table = TG_TABLE_NAME AND q.active AND q.owner_column IS NOT NULL) THEN
        RETURN NULL;
    END IF;
    IF TG_OP IN ('INSERT', 'UPDATE') THEN
        SELECT COALESCE(jsonb_agg(to_jsonb(k)), '[]'::jsonb) INTO v_new FROM kn_new AS k;
    END IF;
    IF TG_OP IN ('UPDATE', 'DELETE') THEN
        SELECT COALESCE(jsonb_agg(to_jsonb(k)), '[]'::jsonb) INTO v_old FROM kn_old AS k;
    END IF;
    FOR d IN
        SELECT x.node, x.meter, sum(x.n)::bigint AS n
        FROM (
            SELECT (r.j ->> 'org_node_id')::uuid AS node, 'quota:' || q.id::text AS meter, r.n
            FROM (SELECT e.j, 1 AS n FROM jsonb_array_elements(v_new) AS e(j)
                  UNION ALL
                  SELECT e.j, -1 AS n FROM jsonb_array_elements(v_old) AS e(j)) AS r
            JOIN public.node_quota AS q
              ON q.tenant_id = v_tenant AND q.meter_table = TG_TABLE_NAME AND q.active AND q.meter = 'records'
            WHERE (r.j ->> 'tenant_id')::uuid = v_tenant
              AND (r.j ->> 'org_node_id') IS NOT NULL
              AND (r.j ->> 'org_node_id')::uuid <> v_tenant
              AND public.kn_meter_matches(r.j, q.where_columns)
        ) AS x
        GROUP BY x.node, x.meter
        HAVING sum(x.n) <> 0
        ORDER BY x.node, x.meter
    LOOP
        INSERT INTO public.org_node_usage AS u (id, tenant_id, org_node_id, meter, used, updated_at)
        VALUES (gen_random_uuid(), v_tenant, d.node, d.meter, GREATEST(0, d.n), now())
        ON CONFLICT ON CONSTRAINT org_node_usage_meter_key
        DO UPDATE SET used = GREATEST(0, u.used + d.n), updated_at = now();
    END LOOP;
    FOR d IN
        SELECT x.quota, x.owner, sum(x.n)::bigint AS n
        FROM (
            SELECT q.id AS quota, (r.j ->> q.owner_column)::uuid AS owner, r.n
            FROM (SELECT e.j, 1 AS n FROM jsonb_array_elements(v_new) AS e(j)
                  UNION ALL
                  SELECT e.j, -1 AS n FROM jsonb_array_elements(v_old) AS e(j)) AS r
            JOIN public.member_quota AS q
              ON q.tenant_id = v_tenant AND q.meter_table = TG_TABLE_NAME AND q.active AND q.owner_column IS NOT NULL
            WHERE (r.j ->> 'tenant_id')::uuid = v_tenant
              AND (r.j ->> q.owner_column) IS NOT NULL
              AND public.kn_meter_matches(r.j, q.where_columns)
        ) AS x
        GROUP BY x.quota, x.owner
        HAVING sum(x.n) <> 0
        ORDER BY x.quota, x.owner
    LOOP
        INSERT INTO public.member_quota_usage AS u (id, tenant_id, member_quota_id, owner_id, used, updated_at)
        VALUES (gen_random_uuid(), v_tenant, d.quota, d.owner, GREATEST(0, d.n), now())
        ON CONFLICT ON CONSTRAINT member_quota_usage_owner_key
        DO UPDATE SET used = GREATEST(0, u.used + d.n), updated_at = now();
    END LOOP;
    RETURN NULL;
END $$;

-- R2, R9: seats. An assignment counts when it is ACTIVE, below the root, and its user is an
-- INTERNAL (`seats`) or PORTAL (`portal-seats`) user whose status is ACTIVE, LOCKED or
-- PENDING_ACTIVATION. The counter is the sum over every assignment of that rule on the user's
-- current row: an assignment write reads its users FOR SHARE, a user write reads its assignments
-- FOR SHARE, so a status change and an assignment write serialize. SECURITY DEFINER (the owner,
-- kn_platform): a node admin's user write must see the user's assignments at every node; every
-- statement names its tenant from the transition rows, and nothing is dynamic.
CREATE FUNCTION public.kn_seat_meter_assignment() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path = pg_catalog, pg_temp AS $$
DECLARE
    v_new jsonb := '[]'::jsonb;
    v_old jsonb := '[]'::jsonb;
    d record;
BEGIN
    IF TG_OP IN ('INSERT', 'UPDATE') THEN
        SELECT COALESCE(jsonb_agg(jsonb_build_object('tenant_id', k.tenant_id, 'user_id', k.user_id,
                   'org_node_id', k.org_node_id, 'status', k.status)), '[]'::jsonb)
          INTO v_new FROM kn_new AS k;
    END IF;
    IF TG_OP IN ('UPDATE', 'DELETE') THEN
        SELECT COALESCE(jsonb_agg(jsonb_build_object('tenant_id', k.tenant_id, 'user_id', k.user_id,
                   'org_node_id', k.org_node_id, 'status', k.status)), '[]'::jsonb)
          INTO v_old FROM kn_old AS k;
    END IF;
    PERFORM 1 FROM public.platform_user AS u
     WHERE (u.tenant_id, u.id) IN (
        SELECT (e.j ->> 'tenant_id')::uuid, (e.j ->> 'user_id')::uuid
        FROM jsonb_array_elements(v_new || v_old) AS e(j))
     ORDER BY u.tenant_id, u.id
       FOR SHARE OF u;
    FOR d IN
        SELECT x.tenant, x.node, x.meter, sum(x.n)::bigint AS n
        FROM (
            SELECT (r.j ->> 'tenant_id')::uuid AS tenant, (r.j ->> 'org_node_id')::uuid AS node,
                   CASE u.user_type WHEN 'INTERNAL' THEN 'seats' ELSE 'portal-seats' END AS meter, r.n
            FROM (SELECT e.j, 1 AS n FROM jsonb_array_elements(v_new) AS e(j)
                  UNION ALL
                  SELECT e.j, -1 AS n FROM jsonb_array_elements(v_old) AS e(j)) AS r
            JOIN public.platform_user AS u
              ON u.tenant_id = (r.j ->> 'tenant_id')::uuid AND u.id = (r.j ->> 'user_id')::uuid
            WHERE r.j ->> 'status' = 'ACTIVE'
              AND (r.j ->> 'org_node_id')::uuid <> (r.j ->> 'tenant_id')::uuid
              AND u.user_type IN ('INTERNAL', 'PORTAL')
              AND u.status IN ('ACTIVE', 'LOCKED', 'PENDING_ACTIVATION')
        ) AS x
        GROUP BY x.tenant, x.node, x.meter
        HAVING sum(x.n) <> 0
        ORDER BY x.tenant, x.node, x.meter
    LOOP
        INSERT INTO public.org_node_usage AS u (id, tenant_id, org_node_id, meter, used, updated_at)
        VALUES (gen_random_uuid(), d.tenant, d.node, d.meter, GREATEST(0, d.n), now())
        ON CONFLICT ON CONSTRAINT org_node_usage_meter_key
        DO UPDATE SET used = GREATEST(0, u.used + d.n), updated_at = now();
    END LOOP;
    RETURN NULL;
END $$;

CREATE FUNCTION public.kn_seat_meter_user() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path = pg_catalog, pg_temp AS $$
DECLARE
    v_changed jsonb;
    d record;
BEGIN
    -- Only users whose seat changes: counted or not, or which meter.
    SELECT COALESCE(jsonb_agg(jsonb_build_object('tenant_id', c.tenant_id, 'user_id', c.user_id,
               'old_meter', c.old_meter, 'new_meter', c.new_meter)), '[]'::jsonb)
      INTO v_changed
      FROM (
        SELECT n.tenant_id, n.id AS user_id,
               CASE WHEN o.user_type IN ('INTERNAL', 'PORTAL') AND o.status IN ('ACTIVE', 'LOCKED', 'PENDING_ACTIVATION')
                    THEN CASE o.user_type WHEN 'INTERNAL' THEN 'seats' ELSE 'portal-seats' END END AS old_meter,
               CASE WHEN n.user_type IN ('INTERNAL', 'PORTAL') AND n.status IN ('ACTIVE', 'LOCKED', 'PENDING_ACTIVATION')
                    THEN CASE n.user_type WHEN 'INTERNAL' THEN 'seats' ELSE 'portal-seats' END END AS new_meter
        FROM kn_new AS n JOIN kn_old AS o ON o.tenant_id = n.tenant_id AND o.id = n.id
      ) AS c
     WHERE c.old_meter IS DISTINCT FROM c.new_meter;
    IF jsonb_array_length(v_changed) = 0 THEN
        RETURN NULL;
    END IF;
    PERFORM 1 FROM public.org_assignment AS a
     WHERE (a.tenant_id, a.user_id) IN (
        SELECT (e.j ->> 'tenant_id')::uuid, (e.j ->> 'user_id')::uuid
        FROM jsonb_array_elements(v_changed) AS e(j))
     ORDER BY a.tenant_id, a.id
       FOR SHARE OF a;
    FOR d IN
        SELECT x.tenant, x.node, x.meter, sum(x.n)::bigint AS n
        FROM (
            SELECT a.tenant_id AS tenant, a.org_node_id AS node, m.meter, m.n
            FROM jsonb_array_elements(v_changed) AS e(j)
            JOIN public.org_assignment AS a
              ON a.tenant_id = (e.j ->> 'tenant_id')::uuid AND a.user_id = (e.j ->> 'user_id')::uuid
            CROSS JOIN LATERAL (VALUES (e.j ->> 'old_meter', -1), (e.j ->> 'new_meter', 1)) AS m(meter, n)
            WHERE m.meter IS NOT NULL AND a.status = 'ACTIVE' AND a.org_node_id <> a.tenant_id
        ) AS x
        GROUP BY x.tenant, x.node, x.meter
        HAVING sum(x.n) <> 0
        ORDER BY x.tenant, x.node, x.meter
    LOOP
        INSERT INTO public.org_node_usage AS u (id, tenant_id, org_node_id, meter, used, updated_at)
        VALUES (gen_random_uuid(), d.tenant, d.node, d.meter, GREATEST(0, d.n), now())
        ON CONFLICT ON CONSTRAINT org_node_usage_meter_key
        DO UPDATE SET used = GREATEST(0, u.used + d.n), updated_at = now();
    END LOOP;
    RETURN NULL;
END $$;

CREATE TRIGGER org_assignment_seat_ins AFTER INSERT ON org_assignment
    REFERENCING NEW TABLE AS kn_new FOR EACH STATEMENT EXECUTE FUNCTION public.kn_seat_meter_assignment();
CREATE TRIGGER org_assignment_seat_upd AFTER UPDATE ON org_assignment
    REFERENCING OLD TABLE AS kn_old NEW TABLE AS kn_new FOR EACH STATEMENT EXECUTE FUNCTION public.kn_seat_meter_assignment();
CREATE TRIGGER org_assignment_seat_del AFTER DELETE ON org_assignment
    REFERENCING OLD TABLE AS kn_old FOR EACH STATEMENT EXECUTE FUNCTION public.kn_seat_meter_assignment();
CREATE TRIGGER platform_user_seat_upd AFTER UPDATE ON platform_user
    REFERENCING OLD TABLE AS kn_old NEW TABLE AS kn_new FOR EACH STATEMENT EXECUTE FUNCTION public.kn_seat_meter_user();

-- R10: the seat counters, built once, here (kn_platform reads every tenant).
INSERT INTO org_node_usage (id, tenant_id, org_node_id, meter, used, updated_at)
SELECT gen_random_uuid(), a.tenant_id, a.org_node_id,
       CASE u.user_type WHEN 'INTERNAL' THEN 'seats' ELSE 'portal-seats' END, count(*), now()
FROM org_assignment AS a
JOIN platform_user AS u ON u.tenant_id = a.tenant_id AND u.id = a.user_id
WHERE a.status = 'ACTIVE' AND a.org_node_id <> a.tenant_id
  AND u.user_type IN ('INTERNAL', 'PORTAL')
  AND u.status IN ('ACTIVE', 'LOCKED', 'PENDING_ACTIVATION')
GROUP BY a.tenant_id, a.org_node_id, CASE u.user_type WHEN 'INTERNAL' THEN 'seats' ELSE 'portal-seats' END;
