\set r random(1, 10000)
BEGIN;
SELECT set_config('app.current_tenant_id', (SELECT tenant_id::text FROM spike.sample WHERE n = :r), true);
SELECT id, action, entity_type, entity_id, "timestamp" FROM public.setup_audit_trail ORDER BY created_at DESC LIMIT 50;
COMMIT;
