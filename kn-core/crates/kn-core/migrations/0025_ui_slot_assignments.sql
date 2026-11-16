-- Kelta Next core schema 0025 (spec p2/34): `ui_slot_assignment` is the `ui-slot-assignments`
-- collection: which view or component renders in a slot, per collection and profile. `collection`
-- and `profile` hold natural keys, as a config reference does. No CHECK on `area`: any value but
-- exactly `app` reads as setup (spec p2/41), so a row changed by SQL fails closed.
CREATE TABLE ui_slot_assignment (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100),
    slot text NOT NULL,
    area text NOT NULL DEFAULT 'app',
    collection text,
    profile text,
    target jsonb NOT NULL,
    title text,
    sort_order integer NOT NULL DEFAULT 0,
    active boolean NOT NULL DEFAULT true,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);
ALTER TABLE ui_slot_assignment ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY ui_slot_assignment FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON ui_slot_assignment FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

-- A page slot's one row per area, collection and profile, whatever the hook saw (spec p2/34 R17).
CREATE UNIQUE INDEX ui_slot_assignment_single ON ui_slot_assignment
    (tenant_id, slot, area, collection, COALESCE(profile, ''))
    WHERE active AND slot IN ('detail.page', 'form.page');
