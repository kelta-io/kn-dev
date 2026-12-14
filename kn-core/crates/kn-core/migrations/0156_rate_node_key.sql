-- Kn-dev spec p9/11 R21: the postauth bundle's third key, `node:<share node>`, keeps its GCRA head
-- beside the tenant's and the member's.
ALTER TABLE rate_tenant_head
    DROP CONSTRAINT rate_tenant_head_key_kind_check,
    ADD CONSTRAINT rate_tenant_head_key_kind_check
        CHECK (key_kind IN ('tenant', 'user', 'node', 'guest-calls', 'guest-records'));
