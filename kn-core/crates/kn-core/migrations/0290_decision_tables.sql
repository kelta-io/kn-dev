-- Kelta Next core schema 0290 (kn-dev spec p10/05): `decision_table` is the `decision-tables`
-- config type, one row per table: rows of conditions to outputs, its hit policy and its tests.
CREATE TABLE decision_table (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100),
    display_name text,
    description text,
    active boolean NOT NULL DEFAULT true,
    inputs jsonb NOT NULL,
    outputs jsonb NOT NULL,
    hit_policy text NOT NULL DEFAULT 'first',
    no_match text NOT NULL DEFAULT 'empty',
    rows jsonb NOT NULL,
    tests jsonb NOT NULL DEFAULT '[]'::jsonb,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);
ALTER TABLE decision_table ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY decision_table FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON decision_table FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
