-- Notification module config content. Core owns this generic metadata table and history;
-- the module package seeds variants during migrate/provision with its own provenance.
CREATE TABLE message_template (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    key text NOT NULL CHECK (char_length(key) <= 100 AND key ~ '^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)*$'),
    locale text NOT NULL CHECK (char_length(locale) <= 35 AND locale ~ '^[a-z]{2,3}(-[A-Za-z0-9]{2,8})*$'),
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 200),
    description text CHECK (char_length(description) <= 2000),
    subject text NOT NULL CHECK (char_length(subject) BETWEEN 1 AND 500),
    html text NOT NULL CHECK (octet_length(html) BETWEEN 1 AND 524288),
    text text CHECK (octet_length(text) <= 524288),
    variables jsonb NOT NULL CHECK (jsonb_typeof(variables) = 'object' AND octet_length(variables::text) <= 524288),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id)
);
-- Locale selection is case-insensitive, while authored locale spelling is retained. The
-- conventional natural-key index name lets the generic unique-error mapper identify locale.
CREATE UNIQUE INDEX message_template_tenant_id_key_locale_key
    ON message_template (tenant_id, key, lower(locale));
ALTER TABLE message_template ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY message_template FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON message_template FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
        NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
        NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
