-- Kelta Next core schema 0444 (kn-dev spec ops/tenant-provisioning Part A): a message no tenant
-- edited is kept once, not copied into every tenant.

-- An unedited message has the same id in every tenant, and keeps it when a tenant takes its copy
-- (A4), so the id is unique per tenant only.
ALTER TABLE ui_message DROP CONSTRAINT ui_message_pkey;
ALTER TABLE ui_message DROP CONSTRAINT ui_message_tenant_id_id_key;
ALTER TABLE ui_message ADD PRIMARY KEY (tenant_id, id);

-- Platform table: the packages' messages as `migrate` last published them (A1).
CREATE TABLE ui_message_packaged (
    id uuid PRIMARY KEY,
    package_key text NOT NULL,
    package_version text NOT NULL,
    natural_key text NOT NULL,
    content_hash text NOT NULL,
    key text NOT NULL,
    locale text NOT NULL,
    area text NOT NULL,
    text jsonb NOT NULL,
    message_set text,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (package_key, natural_key)
);
CREATE INDEX ui_message_packaged_key ON ui_message_packaged (key);
ALTER TABLE ui_message_packaged ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY ui_message_packaged FORCE ROW LEVEL SECURITY;
-- It holds only what the packages ship, so every tenant may read all of it. No policy admits a
-- write: only `migrate` writes it, as kn_platform.
CREATE POLICY packaged_read ON ui_message_packaged FOR SELECT USING (true);

-- Each tenant's untouched messages (A2, A3): of a package it has installed, with no provenance row
-- (it never took a copy, edited or deleted it) and no message of its own under the same key.
CREATE VIEW ui_message_untouched WITH (security_invoker = true) AS
    SELECT i.tenant_id, p.*
    FROM package_install i
    JOIN ui_message_packaged p ON p.package_key = i.package_key
    WHERE NOT EXISTS (SELECT 1 FROM package_resource r
                      WHERE r.tenant_id = i.tenant_id AND r.package_key = p.package_key
                        AND r.resource_type = 'ui-messages' AND r.natural_key = p.natural_key)
      AND NOT EXISTS (SELECT 1 FROM ui_message t
                      WHERE t.tenant_id = i.tenant_id AND t.key = p.key AND lower(t.locale) = lower(p.locale)
                        AND t.message_set IS NOT DISTINCT FROM p.message_set);

-- What a read of `ui-messages` selects from.
CREATE VIEW ui_message_live WITH (security_invoker = true) AS
    SELECT id, tenant_id, key, locale, area, text, message_set, created_at, created_by, updated_at, updated_by
    FROM ui_message
    UNION ALL
    SELECT id, tenant_id, key, locale, area, text, message_set, created_at, NULL::uuid, updated_at, NULL::uuid
    FROM ui_message_untouched;

-- The provenance rows, with the one each untouched message would have (A7).
CREATE VIEW package_resource_live WITH (security_invoker = true) AS
    SELECT tenant_id, package_key, resource_type, natural_key, resource_id, ownership, content_hash, package_version
    FROM package_resource
    UNION ALL
    SELECT tenant_id, package_key, 'ui-messages', natural_key, id, 'CREATED', content_hash, package_version
    FROM ui_message_untouched;

DO $$
DECLARE
    name text;
BEGIN
    FOREACH name IN ARRAY ARRAY['ui_message_packaged', 'ui_message_untouched', 'ui_message_live',
                                'package_resource_live'] LOOP
        EXECUTE format('REVOKE INSERT, UPDATE, DELETE ON %I FROM %I', name, session_user);
    END LOOP;
END
$$;
