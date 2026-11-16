-- Kelta Next core schema 0034 (spec p2/23): `setting_value` holds profile and user values beside
-- tenant values. A user value is a personal row (spec p2/22 → Personal rows). The composite
-- foreign keys keep a value inside its tenant (spec p1/04 Q26).
ALTER TABLE setting_value
    DROP CONSTRAINT setting_value_scope_check,
    DROP CONSTRAINT setting_value_tenant_id_scope_key_key,
    ADD COLUMN profile_id uuid,
    ADD COLUMN user_id uuid,
    ADD CONSTRAINT setting_value_scope_check CHECK (scope IN ('tenant', 'profile', 'user')),
    ADD CONSTRAINT setting_value_profile_check CHECK ((scope = 'profile') = (profile_id IS NOT NULL)),
    ADD CONSTRAINT setting_value_user_check CHECK ((scope = 'user') = (user_id IS NOT NULL)),
    ADD CONSTRAINT setting_value_one_per_scope
        UNIQUE NULLS NOT DISTINCT (tenant_id, scope, profile_id, user_id, key),
    ADD CONSTRAINT setting_value_profile_fkey
        FOREIGN KEY (tenant_id, profile_id) REFERENCES profile (tenant_id, id) ON DELETE CASCADE,
    ADD CONSTRAINT setting_value_user_fkey
        FOREIGN KEY (tenant_id, user_id) REFERENCES platform_user (tenant_id, id) ON DELETE CASCADE;

CREATE INDEX setting_value_user_idx ON setting_value (tenant_id, user_id) WHERE user_id IS NOT NULL;
CREATE INDEX setting_value_profile_idx ON setting_value (tenant_id, profile_id) WHERE profile_id IS NOT NULL;
