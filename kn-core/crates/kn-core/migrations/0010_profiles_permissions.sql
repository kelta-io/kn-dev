-- Profiles and the permissions catalog (spec p2/04 → Schema): the `permissions` catalog, editable
-- profiles with unique names, system grants as rows (no `granted`), object and field grants, and
-- a profile its users hold that cannot be deleted. No tenant runs Kelta Next before Phase 7: the
-- only data change is dropping Phase 1's `granted = false` rows.

-- `permissions` (C1): core package content, one row per system permission.
CREATE TABLE permission (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100),
    display_name text NOT NULL,
    description text,
    category text NOT NULL,
    sort_order integer,
    platform_only boolean NOT NULL DEFAULT false,
    data_actions jsonb NOT NULL DEFAULT '[]' CHECK (jsonb_typeof(data_actions) = 'array'),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);

-- `profiles` (R1, C15): one name per tenant; `isSystem` always set.
UPDATE profile SET is_system = false WHERE is_system IS NULL;
ALTER TABLE profile
    ALTER COLUMN is_system SET DEFAULT false,
    ALTER COLUMN is_system SET NOT NULL,
    ADD CONSTRAINT profile_tenant_id_name_key UNIQUE (tenant_id, name);

-- `profile-system-permissions` (C2): a row is a held permission.
DELETE FROM profile_system_permission WHERE granted = false;
ALTER TABLE profile_system_permission DROP COLUMN granted;

-- `profile-object-permissions` (R4).
CREATE TABLE profile_object_permission (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    profile_id uuid NOT NULL,
    collection_id uuid NOT NULL,
    can_create boolean NOT NULL DEFAULT false,
    can_read boolean NOT NULL DEFAULT false,
    can_edit boolean NOT NULL DEFAULT false,
    can_delete boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, profile_id, collection_id),
    FOREIGN KEY (tenant_id, profile_id) REFERENCES profile (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, collection_id) REFERENCES collection (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX profile_object_permission_collection ON profile_object_permission (tenant_id, collection_id);

-- `profile-field-permissions` (R5, C9, C11).
CREATE TABLE profile_field_permission (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    profile_id uuid NOT NULL,
    field_id uuid NOT NULL,
    visibility text NOT NULL DEFAULT 'VISIBLE' CHECK (visibility IN ('VISIBLE', 'READ_ONLY', 'HIDDEN')),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, profile_id, field_id),
    FOREIGN KEY (tenant_id, profile_id) REFERENCES profile (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, field_id) REFERENCES field (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX profile_field_permission_field ON profile_field_permission (tenant_id, field_id);

-- R7: a profile its users hold is not deleted (the `profiles` delete guard refuses first).
ALTER TABLE platform_user
    DROP CONSTRAINT platform_user_tenant_id_profile_id_fkey,
    ADD CONSTRAINT platform_user_tenant_id_profile_id_fkey
        FOREIGN KEY (tenant_id, profile_id) REFERENCES profile (tenant_id, id) ON DELETE RESTRICT;

DO $$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['permission', 'profile_object_permission', 'profile_field_permission'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', t);
        EXECUTE format('CREATE POLICY tenant_isolation ON %I FOR ALL '
                       'USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()), '
                       'NULLIF(current_setting(''app.current_tenant_id'', true), '''')::uuid)) '
                       'WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()), '
                       'NULLIF(current_setting(''app.current_tenant_id'', true), '''')::uuid))', t);
    END LOOP;
END
$$;
