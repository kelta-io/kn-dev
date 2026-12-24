-- Kn-dev spec ops/ui-portability R7: a write reads the required renderers in its own transaction.
-- The settings tables are platform tables no tenant transaction can read (0004), so this answers
-- the one setting, whose exposure is `client`, and nothing else. No row: no definition is seeded.
CREATE FUNCTION kn_required_renderers() RETURNS jsonb
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, public
AS $$
    SELECT COALESCE(p.value, d.default_value)
    FROM public.setting_definition d
    LEFT JOIN public.setting_platform_value p ON p.key = d.key AND p.scope = 'platform'
    WHERE d.key = 'ui.portability.required-renderers'
$$;

REVOKE ALL ON FUNCTION kn_required_renderers() FROM PUBLIC;
DO $$
BEGIN
    EXECUTE format('GRANT EXECUTE ON FUNCTION kn_required_renderers() TO %I, kn_org_root', session_user);
END
$$;
