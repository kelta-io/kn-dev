-- Kelta Next core schema 0443 (spec p1/08 C23): two natural keys' unique constraints take the name
-- PostgreSQL gives them, which is how the query engine maps a violation to its field. Under any
-- other name a duplicate that passes the validator answers `500`.

-- One row per member and at most one default row (null member), as before.
DROP INDEX user_entitlement_one_per_member;
ALTER TABLE user_entitlement
    ADD CONSTRAINT user_entitlement_tenant_id_user_id_key UNIQUE NULLS NOT DISTINCT (tenant_id, user_id);

ALTER TABLE platform_user RENAME CONSTRAINT platform_user_email_unique TO platform_user_tenant_id_email_key;
