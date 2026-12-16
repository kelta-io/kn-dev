-- Kelta Next core schema 0330 (kn-dev spec p10/11, dynamic fields): the `DEFINED_VALUES` field type
-- and the definition collections.
--
-- `field_type.behavior` is the one closed enum code recognises (C3). `field_definition_set` is the
-- `field-definition-sets` data collection (R1): a set names the field it serves, a selector, an
-- effective period and a version; `field_definition` is its item rows (R2), a `MASTER_DETAIL`
-- child that sits at its set's node. Published sets never overlap in time for one
-- `(field, selector)` (R7): a partial exclusion constraint, because a draft may overlap (a plain
-- range key would refuse the draft too).

ALTER TABLE field_type ADD COLUMN behavior text CHECK (behavior IN ('none', 'defined-values'));

CREATE TABLE field_definition_set (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    org_node_id uuid NOT NULL,
    field_id uuid NOT NULL,
    selector jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(selector) = 'object'),
    selector_hash text NOT NULL,
    effective_from date NOT NULL,
    effective_to date,
    version integer CHECK (version IS NULL OR version >= 1),
    status text NOT NULL DEFAULT 'draft' CHECK (status IN ('draft', 'published', 'retired')),
    description text CHECK (description IS NULL OR char_length(description) <= 2000),
    published_at timestamptz,
    published_by uuid,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    CHECK (effective_to IS NULL OR effective_to >= effective_from),
    FOREIGN KEY (tenant_id, field_id) REFERENCES field (tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, org_node_id) REFERENCES org_node (tenant_id, id),
    -- R6: a version is taken once per (field, selector), gaplessly, and never reused.
    CONSTRAINT field_definition_set_version UNIQUE (tenant_id, field_id, selector_hash, version),
    -- R7: one published definition per period; a retired set still holds its period.
    CONSTRAINT field_definition_set_period EXCLUDE USING gist (
        tenant_id WITH =, field_id WITH =, selector_hash WITH =,
        daterange(effective_from, effective_to, '[]') WITH &&)
        WHERE (status <> 'draft')
);
CREATE INDEX field_definition_set_resolve ON field_definition_set (tenant_id, field_id, selector_hash, effective_from)
    WHERE status <> 'draft';
CREATE INDEX field_definition_set_created ON field_definition_set (tenant_id, created_at DESC, id DESC);
CREATE INDEX no_field_definition_set ON field_definition_set (tenant_id, org_node_id, created_at, id);

CREATE TABLE field_definition (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    org_node_id uuid NOT NULL,
    set_id uuid NOT NULL,
    key text NOT NULL CHECK (key ~ '^[a-z][A-Za-z0-9_]{0,63}$'),
    label text NOT NULL CHECK (char_length(label) BETWEEN 1 AND 200),
    type text NOT NULL,
    required boolean NOT NULL DEFAULT false,
    item_order integer,
    item_group text CHECK (item_group IS NULL OR char_length(item_group) <= 100),
    help_text text CHECK (help_text IS NULL OR char_length(help_text) <= 1000),
    default_value jsonb,
    min_length integer CHECK (min_length IS NULL OR min_length >= 0),
    max_length integer CHECK (max_length IS NULL OR max_length >= 0),
    min_value double precision,
    max_value double precision,
    pattern text CHECK (pattern IS NULL OR char_length(pattern) <= 1000),
    options jsonb CHECK (options IS NULL OR jsonb_typeof(options) = 'array'),
    picklist text,
    visible_when jsonb,
    required_when jsonb,
    read_permission text,
    write_permission text,
    searchable boolean NOT NULL DEFAULT false,
    filterable boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, set_id, key),
    FOREIGN KEY (tenant_id, set_id) REFERENCES field_definition_set (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, org_node_id) REFERENCES org_node (tenant_id, id)
);
CREATE INDEX field_definition_created ON field_definition (tenant_id, created_at DESC, id DESC);
CREATE INDEX no_field_definition ON field_definition (tenant_id, org_node_id, created_at, id);

-- Both tables carry the tenant policy and the node policy set, copied from a table that kn-db's
-- `tree_policies(Node)` made (`schema::tests` compares the set of names with kn-db's).
DO $tables$
DECLARE
 t text;
 p record;
BEGIN
 FOREACH t IN ARRAY ARRAY['field_definition_set', 'field_definition'] LOOP
  EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
  EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', t);
  EXECUTE format($q$CREATE POLICY tenant_isolation ON %I FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))$q$, t);
  FOR p IN SELECT policyname, cmd, roles, qual, with_check FROM pg_policies
           WHERE schemaname = 'public' AND tablename = 'calculation_run' AND policyname LIKE 'org\_node\_%' LOOP
   EXECUTE format('CREATE POLICY %I ON public.%I AS RESTRICTIVE FOR %s TO %s%s%s',
     p.policyname, t, p.cmd,
     CASE WHEN p.roles = ARRAY['kn_org_root']::name[] THEN 'kn_org_root' ELSE 'SESSION_USER' END,
     CASE WHEN p.qual IS NULL THEN '' ELSE ' USING (' || replace(p.qual, 'calculation_run.', '') || ')' END,
     CASE WHEN p.with_check IS NULL THEN '' ELSE ' WITH CHECK (' || replace(p.with_check, 'calculation_run.', '') || ')' END);
  END LOOP;
 END LOOP;
END $tables$;
