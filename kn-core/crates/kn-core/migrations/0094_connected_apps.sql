-- Kelta Next core schema 0094 (kn-dev spec p5/08): `connected_app` is the `connected-apps`
-- collection, a tenant's OAuth 2.0 clients. The JSON attributes are checked by the hook
-- `connected-app-rules` against their kn-protocol schemas and the combination rules (C3), never by
-- a CHECK. The item never holds a secret: kn-identity keeps each secret's verifier (C5).
--
-- `client_id` is unique across the platform (C2): a `client_id` names one app at one issuer, and
-- kn-identity resolves it after `identity.clients`. `principal_id` is the app's `SERVICE` user
-- (C14), as text because the field is a `STRING` attribute; `principal_ref` is its uuid form for
-- the foreign key, so a principal is never deleted under its app.
CREATE TABLE connected_app (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (name ~ '^[a-z0-9][a-z0-9._-]{0,99}$'),
    display_name text CHECK (char_length(display_name) <= 200),
    description text CHECK (char_length(description) <= 1000),
    client_type text NOT NULL CHECK (client_type IN ('confidential', 'public')),
    grant_types jsonb NOT NULL,
    redirect_uris jsonb NOT NULL DEFAULT '[]'::jsonb,
    scopes jsonb NOT NULL,
    access_token_ttl_seconds integer NOT NULL DEFAULT 900 CHECK (access_token_ttl_seconds BETWEEN 300 AND 3600),
    active boolean NOT NULL DEFAULT true,
    permissions jsonb NOT NULL DEFAULT '{}'::jsonb,
    client_id text NOT NULL CHECK (client_id ~ '^kca_[0-9a-hjkmnp-tv-z]{26}$'),
    principal_id text CHECK (principal_id ~ '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'),
    principal_ref uuid GENERATED ALWAYS AS (principal_id::uuid) STORED,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name),
    UNIQUE (client_id),
    UNIQUE (principal_ref),
    FOREIGN KEY (tenant_id, principal_ref) REFERENCES platform_user (tenant_id, id) ON DELETE RESTRICT
);

ALTER TABLE connected_app ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY connected_app FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON connected_app FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
