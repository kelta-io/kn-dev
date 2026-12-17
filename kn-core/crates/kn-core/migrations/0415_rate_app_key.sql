-- Kn-dev spec p10/15 R17: the postauth bundle's app key, `app:<client id>`, keeps its GCRA head
-- beside the tenant's, the member's and the node's.
ALTER TABLE rate_tenant_head
    DROP CONSTRAINT rate_tenant_head_key_kind_check,
    ADD CONSTRAINT rate_tenant_head_key_kind_check
        CHECK (key_kind IN ('tenant', 'user', 'node', 'app', 'guest-calls', 'guest-records'));
