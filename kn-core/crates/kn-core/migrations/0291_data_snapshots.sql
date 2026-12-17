-- Kelta Next core schema 0291 (kn-dev spec p10/07 R1, R8, R12-R14): data snapshots.
-- `snapshot_spec` is the `snapshot-specs` config type (a recipe). `data_snapshot` is the
-- `data-snapshots` collection: an immutable capture, written only by the capture route and the
-- flow tool. `data_snapshot_item` holds the pinned values (kind, key, version, value, digest);
-- an item is never updated, but erasure may take a record item's value out (R27), so the value
-- column is nullable and `redacted` says why. Items follow their snapshot's node.
CREATE TABLE snapshot_spec (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (name ~ '^[a-z0-9][a-z0-9._-]{0,99}$'),
    description text,
    params jsonb NOT NULL DEFAULT '[]'::jsonb,
    settings jsonb NOT NULL DEFAULT '[]'::jsonb,
    config jsonb NOT NULL DEFAULT '[]'::jsonb,
    records jsonb NOT NULL DEFAULT '[]'::jsonb,
    permission text,
    retain_days integer CHECK (retain_days IS NULL OR retain_days >= 0),
    active boolean NOT NULL DEFAULT true,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);
ALTER TABLE snapshot_spec ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY snapshot_spec FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON snapshot_spec FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

CREATE TABLE data_snapshot (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    org_node_id uuid NOT NULL,
    spec text NOT NULL,
    spec_version integer,
    label text,
    parameters jsonb NOT NULL DEFAULT '{}'::jsonb,
    algorithm text NOT NULL,
    digest text NOT NULL,
    item_count integer NOT NULL,
    byte_size integer NOT NULL,
    captured_at timestamptz NOT NULL,
    captured_by_id uuid,
    subject_collection text,
    subject_id uuid,
    retain_until timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id)
);
CREATE INDEX data_snapshot_spec ON data_snapshot (tenant_id, spec, captured_at DESC, id);
CREATE INDEX data_snapshot_subject ON data_snapshot (tenant_id, subject_collection, subject_id, captured_at DESC) WHERE subject_id IS NOT NULL;
CREATE INDEX data_snapshot_age ON data_snapshot (tenant_id, captured_at, id);
CREATE INDEX data_snapshot_retention ON data_snapshot (tenant_id, retain_until, id) WHERE retain_until IS NOT NULL;
CREATE INDEX no_data_snapshot ON data_snapshot (tenant_id, org_node_id, created_at, id);
ALTER TABLE data_snapshot ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY data_snapshot FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON data_snapshot FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
CREATE POLICY org_node_reach ON public.data_snapshot AS RESTRICTIVE FOR ALL TO SESSION_USER
    USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)))
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_insert ON public.data_snapshot AS RESTRICTIVE FOR INSERT TO kn_org_root
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_update ON public.data_snapshot AS RESTRICTIVE FOR UPDATE TO kn_org_root
    USING (true) WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));

CREATE TABLE data_snapshot_item (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    org_node_id uuid NOT NULL,
    snapshot_id uuid NOT NULL,
    ordinal integer NOT NULL,
    kind text NOT NULL CHECK (kind IN ('setting', 'config', 'record')),
    item_key jsonb NOT NULL,
    collection_name text,
    record_id uuid,
    version bigint,
    value jsonb,
    fields_omitted jsonb NOT NULL DEFAULT '[]'::jsonb,
    redacted boolean NOT NULL DEFAULT false,
    digest text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, snapshot_id, ordinal),
    FOREIGN KEY (tenant_id, snapshot_id) REFERENCES data_snapshot (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX no_data_snapshot_item ON data_snapshot_item (tenant_id, org_node_id, created_at, id);
-- R27: the records an erasure must reach, found without a scan of every value.
CREATE INDEX data_snapshot_item_record ON data_snapshot_item (tenant_id, collection_name, record_id) WHERE kind = 'record';
ALTER TABLE data_snapshot_item ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY data_snapshot_item FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON data_snapshot_item FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
CREATE POLICY org_node_reach ON public.data_snapshot_item AS RESTRICTIVE FOR ALL TO SESSION_USER
    USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)))
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_insert ON public.data_snapshot_item AS RESTRICTIVE FOR INSERT TO kn_org_root
    WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));
CREATE POLICY org_node_root_update ON public.data_snapshot_item AS RESTRICTIVE FOR UPDATE TO kn_org_root
    USING (true) WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)) AND c.ancestor_id = (SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid) AND c.descendant_id = org_node_id));

-- R21, R26: whether a column of another table references a snapshot. A user collection's lookup to
-- `data_snapshot` is a foreign key `ON DELETE SET NULL`, which would clear the reference silently,
-- so a delete asks first. SECURITY INVOKER: the caller's row level security decides which rows it
-- can see, so the answer covers the caller's reach only; the retention job runs at the root.
CREATE FUNCTION kn_data_snapshot_held(p_snapshot uuid) RETURNS boolean
    LANGUAGE plpgsql STABLE AS $$
DECLARE
    holder record;
    found boolean;
BEGIN
    FOR holder IN
        SELECT c.conrelid::regclass::text AS table_name, quote_ident(a.attname) AS column_name
        FROM pg_constraint c
        JOIN pg_attribute a ON a.attrelid = c.conrelid AND a.attnum = ANY (c.conkey)
        WHERE c.contype = 'f' AND c.confrelid = 'data_snapshot'::regclass
          AND c.conrelid <> 'data_snapshot_item'::regclass
          AND a.attname <> 'tenant_id'
    LOOP
        EXECUTE format('SELECT EXISTS (SELECT 1 FROM %s WHERE %s = $1)', holder.table_name, holder.column_name)
            INTO found USING p_snapshot;
        IF found THEN
            RETURN true;
        END IF;
    END LOOP;
    RETURN false;
END;
$$;

-- Kn-dev spec p10/07 R25: a document names the snapshot it was generated beside, and its digest.
-- The foreign key restricts a snapshot's delete, and `kn_data_snapshot_held` sees it.
ALTER TABLE document
    ADD COLUMN snapshot_id uuid,
    ADD COLUMN snapshot_digest text,
    ADD CONSTRAINT document_snapshot_pair CHECK ((snapshot_id IS NULL) = (snapshot_digest IS NULL)),
    ADD CONSTRAINT document_snapshot_fk FOREIGN KEY (tenant_id, snapshot_id)
        REFERENCES data_snapshot (tenant_id, id) ON DELETE RESTRICT;
