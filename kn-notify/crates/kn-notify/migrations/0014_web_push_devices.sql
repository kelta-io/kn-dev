-- P6.14: one existing tenant/member registry, with distinct protected web revisions.
-- Core owns the vault DEK; native registrations keep their original token and constraints.
ALTER TABLE notify.push_device ALTER COLUMN token DROP NOT NULL;
ALTER TABLE notify.push_device ADD COLUMN web_revision uuid;
ALTER TABLE notify.push_device ADD COLUMN web_key_version text;
ALTER TABLE notify.push_device ADD COLUMN web_origin text;
ALTER TABLE notify.push_device ADD COLUMN web_public_key text;
ALTER TABLE notify.push_device ADD COLUMN web_endpoint_digest text;
ALTER TABLE notify.push_device ADD COLUMN web_envelope bytea;
ALTER TABLE notify.push_device ADD COLUMN web_kid bytea;
ALTER TABLE notify.push_device DROP CONSTRAINT push_device_platform_check;
ALTER TABLE notify.push_device ADD CONSTRAINT push_device_platform_check CHECK (platform IN ('apple','android','web'));
ALTER TABLE notify.push_device DROP CONSTRAINT push_device_token_check;
ALTER TABLE notify.push_device ADD CONSTRAINT push_device_token_check CHECK (
    (platform = 'apple' AND token IS NOT NULL AND token ~ '^[0-9a-f]{64,200}$')
    OR (platform = 'android' AND token IS NOT NULL AND token ~ '^[A-Za-z0-9_:-]{20,4096}$' AND environment = 'production')
    OR (platform = 'web' AND token IS NULL AND environment = 'production')
);
ALTER TABLE notify.push_device DROP CONSTRAINT push_device_app_id_check;
ALTER TABLE notify.push_device ADD CONSTRAINT push_device_app_id_check CHECK (
    char_length(app_id) BETWEEN 12 AND 255 AND (
        (platform = 'apple' AND app_id ~ '^[A-Z0-9]{10}\.[A-Za-z0-9.-]+$')
        OR (platform = 'android' AND app_id ~ '^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+$')
        OR (platform = 'web' AND app_id ~ '^kca_[0-9a-hjkmnp-tv-z]{26}$')));
ALTER TABLE notify.push_device ADD CONSTRAINT push_device_web_material CHECK (
    (platform <> 'web' AND web_revision IS NULL AND web_key_version IS NULL AND web_origin IS NULL
        AND web_public_key IS NULL AND web_endpoint_digest IS NULL AND web_envelope IS NULL AND web_kid IS NULL)
    OR (platform = 'web' AND web_revision IS NOT NULL AND web_revision <> '00000000-0000-0000-0000-000000000000'
        AND web_key_version IS NOT NULL AND web_key_version ~ '^[A-Za-z0-9_.-]{1,64}$'
        AND web_origin IS NOT NULL AND char_length(web_origin) BETWEEN 9 AND 255 AND web_origin LIKE 'https://%'
        AND web_public_key IS NOT NULL AND web_public_key ~ '^[A-Za-z0-9_-]{87}$'
        AND web_endpoint_digest IS NOT NULL AND web_endpoint_digest ~ '^[A-Za-z0-9_-]{43}$'
        AND web_envelope IS NOT NULL AND octet_length(web_envelope) BETWEEN 47 AND 4143
        AND substring(web_envelope FROM 1 FOR 3) = decode('4b5602','hex')
        AND web_kid IS NOT NULL AND octet_length(web_kid)=16 AND substring(web_envelope FROM 4 FOR 16)=web_kid)
);
CREATE UNIQUE INDEX push_device_web_endpoint ON notify.push_device(tenant_id,app_id,web_endpoint_digest) WHERE platform='web';
CREATE INDEX push_device_web_kid ON notify.push_device(tenant_id,web_kid,id) WHERE platform='web';
