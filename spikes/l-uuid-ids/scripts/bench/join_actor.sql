\set r random(1, 10000)
SELECT a.id, a.action, u.email FROM public.setup_audit_trail a JOIN public.platform_user u ON u.id = a.user_id WHERE a.tenant_id = (SELECT tenant_id FROM spike.sample WHERE n = :r) ORDER BY a.created_at DESC LIMIT 50;
