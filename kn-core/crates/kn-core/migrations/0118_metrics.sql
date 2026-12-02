-- Kelta Next core schema 0118 (kn-dev spec p8/09 R1): `metric` is the `metrics` config type, a
-- tenant's named measures of one user collection. `measure`, `filter`, `dimensions` and `format`
-- are JSON (kn-protocol metric-definition.v1); their rules (types, the list grammar, the presets)
-- are core-authz's write check, never a CHECK.
CREATE TABLE metric (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100 AND name ~ '^[a-z][a-z0-9_-]*$'),
    display_name text NOT NULL CHECK (char_length(display_name) BETWEEN 1 AND 255),
    description text CHECK (char_length(description) <= 2000),
    synonyms jsonb CHECK (synonyms IS NULL OR jsonb_typeof(synonyms) = 'array'),
    collection text NOT NULL CHECK (char_length(collection) BETWEEN 1 AND 100),
    measure jsonb NOT NULL CHECK (jsonb_typeof(measure) = 'object'),
    filter jsonb CHECK (filter IS NULL OR jsonb_typeof(filter) = 'object'),
    time_field text CHECK (char_length(time_field) <= 100),
    dimensions jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(dimensions) = 'array'),
    format jsonb CHECK (format IS NULL OR jsonb_typeof(format) = 'object'),
    good_direction text NOT NULL DEFAULT 'up' CHECK (good_direction IN ('up', 'down', 'none')),
    default_range text NOT NULL DEFAULT '30d' CHECK (char_length(default_range) BETWEEN 1 AND 32),
    active boolean NOT NULL DEFAULT true,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);
-- A collection's metrics (the metric-definitions list reads the active ones).
CREATE INDEX metric_collection ON metric (tenant_id, collection, name);
ALTER TABLE metric ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY metric FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON metric FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
