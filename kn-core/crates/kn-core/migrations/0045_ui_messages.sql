-- Kelta Next core schema 0045 (spec p2/41 → Copy): `ui_message` is the `ui-messages` collection,
-- admin and app copy per key and locale. The `ui-messages` hook checks the text's shape, the
-- reserved key prefixes and the packaged placeholders; readers tolerate a row SQL wrote.
CREATE TABLE ui_message (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    key text NOT NULL CHECK (char_length(key) <= 120 AND key ~ '^[a-z][a-zA-Z0-9]*(\.[a-zA-Z0-9-]+)+$'),
    locale text NOT NULL CHECK (char_length(locale) <= 20 AND locale ~ '^[a-z]{2,3}([_-][A-Za-z0-9]{2,8})*$'),
    area text NOT NULL DEFAULT 'setup' CHECK (area IN ('setup', 'app')),
    text jsonb NOT NULL CHECK (jsonb_typeof(text) IN ('string', 'object')),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id)
);
-- Locale is unique ignoring case per key, while its authored spelling is kept (as
-- `message_template`). The conventional natural-key index name lets the generic unique-error
-- mapper name `locale`.
CREATE UNIQUE INDEX ui_message_tenant_id_key_locale_key
    ON ui_message (tenant_id, key, lower(locale));
ALTER TABLE ui_message ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY ui_message FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON ui_message FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
