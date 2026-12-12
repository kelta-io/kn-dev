-- Kelta Next core schema 0129 (kn-dev spec p9/01 C6): every `tenant_isolation` policy this service owns becomes
-- one init plan, `<column> = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting(…), '')::uuid))`,
-- for USING and WITH CHECK alike: kn-db's `policy::policy_expression`, the form
-- `testing::check_catalog` compares against. The binding is then read once per statement, also
-- beside a second, restrictive policy (spec p9/00's result → C6). A tenant's data schema (`t_<hex>`) is rewritten
-- by the post-migrate step `rewrite-tenant-isolation`, one `PlatformTx` per tenant, so no single
-- transaction takes every tenant table's lock. The column is `tenant_id`, or
-- `id` on a table that has none (the `tenant` table itself).
DO $$
DECLARE
    p record;
    col text;
    expr text;
BEGIN
    FOR p IN
        SELECT schemaname, tablename FROM pg_policies
        WHERE policyname = 'tenant_isolation' AND schemaname IN ('public', 'kn_data', 'audit_queue')
        ORDER BY schemaname, tablename
    LOOP
        col := CASE WHEN EXISTS (
                        SELECT 1 FROM pg_attribute a
                        WHERE a.attrelid = format('%I.%I', p.schemaname, p.tablename)::regclass
                          AND a.attname = 'tenant_id' AND NOT a.attisdropped)
                    THEN 'tenant_id' ELSE 'id' END;
        expr := format('(%I = (SELECT COALESCE(kn_pinned_tenant(), '
                       'NULLIF(current_setting(''app.current_tenant_id'', true), '''')::uuid)))', col);
        EXECUTE format('ALTER POLICY tenant_isolation ON %I.%I USING %s WITH CHECK %s',
                       p.schemaname, p.tablename, expr, expr);
    END LOOP;
END $$;
