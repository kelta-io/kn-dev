-- The record page as a work surface (kn-dev spec p8/23). A collection names the related lists its
-- default record page draws (`relatedLists`) and the fields its header shows (`keyFields`); both
-- default to none, so a reverse reference is no related list until the parent opts in (C1, C6).
ALTER TABLE collection
    ADD COLUMN related_lists jsonb NOT NULL DEFAULT '[]'::jsonb,
    ADD COLUMN key_fields jsonb NOT NULL DEFAULT '[]'::jsonb;

-- `ui-record-actions` (kn-dev spec p8/23 R11): a button a collection's record page offers, as
-- data. `collection`, `profile` and the flow of a `flow` action hold natural keys, as a config
-- reference does.
CREATE TABLE ui_record_action (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100),
    collection text NOT NULL,
    profile text,
    label text NOT NULL,
    icon text,
    kind text NOT NULL,
    config jsonb NOT NULL,
    visible_when text,
    confirm jsonb,
    placement text NOT NULL DEFAULT 'menu',
    sort_order integer NOT NULL DEFAULT 0,
    active boolean NOT NULL DEFAULT true,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);
ALTER TABLE ui_record_action ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY ui_record_action FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON ui_record_action
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
