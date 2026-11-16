-- Kelta Next core schema 0090 (kn-dev spec p4/13 C1, C5): entitlements as data, and member quotas.
--
-- `user_entitlement` (`user-entitlements`) holds one member's resolved entitlements, or the
-- tenant's default (a row with no user). A unique index keeps one row per member and at most one
-- default row. A deleted user's row goes with them (the foreign key cascades).
--
-- `member_quota` (`member-quotas`) is a config type: a spec p2/06 `count` quota whose limit is
-- per owner and comes from the owner's entitlement row. The write path reads a collection's active
-- quotas in the write's own transaction, so the index is on (tenant, collection).

CREATE TABLE user_entitlement (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    user_id uuid,
    "values" jsonb NOT NULL,
    plan_code text CHECK (char_length(plan_code) <= 64),
    source text CHECK (source IN ('subscription', 'pass', 'default')),
    subscription_status text CHECK (char_length(subscription_status) <= 32),
    valid_until timestamptz,
    provider text CHECK (char_length(provider) <= 100),
    computed_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, user_id) REFERENCES platform_user (tenant_id, id) ON DELETE CASCADE
);
CREATE UNIQUE INDEX user_entitlement_one_per_member
    ON user_entitlement (tenant_id, COALESCE(user_id, '00000000-0000-0000-0000-000000000000'::uuid));

ALTER TABLE user_entitlement ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY user_entitlement FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON user_entitlement FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

CREATE TABLE member_quota (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (name ~ '^[a-z][a-z0-9-]{0,62}$'),
    label text NOT NULL CHECK (char_length(label) <= 200),
    collection text NOT NULL,
    entitlement text NOT NULL,
    where_filter jsonb,
    applies_to jsonb NOT NULL DEFAULT '["PORTAL"]'::jsonb,
    -- A number from 0 to 1000000000, or JSON null / NULL for no limit.
    default_limit jsonb CHECK (default_limit IS NULL OR jsonb_typeof(default_limit) IN ('number', 'null')),
    message text CHECK (char_length(message) <= 500),
    active boolean NOT NULL DEFAULT true,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);
CREATE INDEX member_quota_collection ON member_quota (tenant_id, collection) WHERE active;

ALTER TABLE member_quota ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY member_quota FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON member_quota FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
