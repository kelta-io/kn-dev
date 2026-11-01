\set r random(1, 10000)
SELECT id, action, entity_type, entity_id, "timestamp" FROM public.setup_audit_trail WHERE tenant_id = (SELECT tenant_id FROM spike.sample WHERE n = :r) ORDER BY created_at DESC LIMIT 50;
