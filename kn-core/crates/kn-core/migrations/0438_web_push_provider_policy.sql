-- P6.14 A6: browser enrollment independently compares the current platform deny policy with
-- the policy used for DNS preflight. Platform settings are RLS-protected. Expose only this
-- nonsecret setting and hold its shared transaction fence until the caller commits.
CREATE FUNCTION web_push_provider_policy() RETURNS jsonb
    LANGUAGE plpgsql VOLATILE SECURITY DEFINER
    SET search_path = pg_catalog, public
AS $$
DECLARE
    policy jsonb;
    push_enabled jsonb;
    bound uuid := COALESCE((SELECT kn_pinned_tenant()), NULLIF(current_setting('app.current_tenant_id',true),'')::uuid);
    edition_code text;
    tier_found uuid;
BEGIN
    IF bound IS NULL THEN
        RAISE EXCEPTION 'browser policy needs a tenant binding' USING ERRCODE = '42501';
    END IF;
    PERFORM pg_advisory_xact_lock_shared(1802401616,1);
    SELECT COALESCE((SELECT v.value FROM setting_platform_value v
        WHERE v.key = d.key AND v.scope = 'platform' AND v.tier_id IS NULL), d.default_value)
        INTO policy
        FROM setting_definition d WHERE d.key = 'net.egress.denied-cidrs'
        AND d.allowed_scopes = '["platform"]'::jsonb AND d.exposure = 'platform';
    -- The existing push-enabled setting resolves tenant, tier, platform, default, like
    -- kn-settings. Re-read it after the fence as well: cached platform/tenant layers are
    -- insufficient to authorize a mutation after an administrator turns push off.
    SELECT NULLIF(upper(btrim(t.edition)), '') INTO edition_code FROM tenant t WHERE t.id=bound;
    SELECT r.id INTO tier_found FROM tier r WHERE upper(r.code)=edition_code;
    IF tier_found IS NULL THEN
        SELECT r.id INTO tier_found FROM tier r WHERE upper(r.code)=(
            SELECT upper(btrim(COALESCE((SELECT v.value FROM setting_platform_value v
                WHERE v.scope='platform' AND v.key='tenancy.default-tier'),d.default_value) #>> '{}'))
            FROM setting_definition d WHERE d.key='tenancy.default-tier');
    END IF;
    SELECT COALESCE(
        (SELECT v.value FROM setting_value v WHERE v.tenant_id=bound AND v.scope='tenant' AND v.key=d.key),
        (SELECT v.value FROM setting_platform_value v WHERE v.scope='tier' AND v.tier_id=tier_found AND v.key=d.key),
        (SELECT v.value FROM setting_platform_value v WHERE v.scope='platform' AND v.key=d.key), d.default_value)
        INTO push_enabled FROM setting_definition d WHERE d.key='notify.push.enabled';
    RETURN jsonb_build_object('deniedCidrs',policy,'pushEnabled',push_enabled);
END
$$;
REVOKE ALL ON FUNCTION web_push_provider_policy() FROM PUBLIC;
DO $$
BEGIN
    EXECUTE format('GRANT EXECUTE ON FUNCTION web_push_provider_policy() TO %I', session_user);
END
$$;

-- The setting may be installed/changed by its package, overridden, reset or removed. Key changes
-- also fence the transition to/from this exact setting; neither an absent override nor a missing
-- definition can race the final preflight comparison.
CREATE FUNCTION web_push_provider_policy_guard() RETURNS trigger
    LANGUAGE plpgsql SET search_path = pg_catalog, public
AS $$
BEGIN
    IF (TG_OP <> 'INSERT' AND OLD.key IN ('net.egress.denied-cidrs','notify.push.enabled','tenancy.default-tier'))
        OR (TG_OP <> 'DELETE' AND NEW.key IN ('net.egress.denied-cidrs','notify.push.enabled','tenancy.default-tier')) THEN
        PERFORM pg_advisory_xact_lock(1802401616,1);
    END IF;
    IF TG_OP = 'DELETE' THEN RETURN OLD; END IF;
    RETURN NEW;
END
$$;
CREATE TRIGGER setting_platform_value_web_push_policy BEFORE INSERT OR UPDATE OR DELETE ON setting_platform_value
    FOR EACH ROW EXECUTE FUNCTION web_push_provider_policy_guard();
CREATE TRIGGER setting_definition_web_push_policy BEFORE INSERT OR UPDATE OR DELETE ON setting_definition
    FOR EACH ROW EXECUTE FUNCTION web_push_provider_policy_guard();
CREATE TRIGGER setting_value_web_push_policy BEFORE INSERT OR UPDATE OR DELETE ON setting_value
    FOR EACH ROW EXECUTE FUNCTION web_push_provider_policy_guard();
CREATE FUNCTION web_push_tier_policy_guard() RETURNS trigger
    LANGUAGE plpgsql SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM pg_advisory_xact_lock(1802401616,1);
    IF TG_OP = 'DELETE' THEN RETURN OLD; END IF;
    RETURN NEW;
END
$$;
CREATE TRIGGER tier_web_push_policy BEFORE INSERT OR UPDATE OR DELETE ON tier
    FOR EACH ROW EXECUTE FUNCTION web_push_tier_policy_guard();

-- A sandbox is routable only with its parent ACTIVE. The tenant's RLS role cannot inspect a
-- parent row; this exact projection locks the bound tenant and its real parent through commit,
-- never reads another tenant selected by a caller, and returns one boolean.
CREATE FUNCTION web_push_tenant_routable(p_slug text) RETURNS boolean
    LANGUAGE plpgsql VOLATILE SECURITY DEFINER
    SET search_path = pg_catalog, public
AS $$
DECLARE
    bound uuid := COALESCE((SELECT kn_pinned_tenant()), NULLIF(current_setting('app.current_tenant_id',true),'')::uuid);
    parent uuid;
    active boolean;
BEGIN
    IF bound IS NULL THEN RETURN false; END IF;
    SELECT t.parent_tenant_id INTO parent FROM tenant t
        WHERE t.id = bound AND t.slug = p_slug AND t.status = 'ACTIVE' FOR SHARE;
    IF NOT FOUND THEN RETURN false; END IF;
    IF parent IS NULL THEN RETURN true; END IF;
    SELECT p.status = 'ACTIVE' INTO active FROM tenant p WHERE p.id = parent FOR SHARE;
    RETURN COALESCE(active,false);
END
$$;
REVOKE ALL ON FUNCTION web_push_tenant_routable(text) FROM PUBLIC;
DO $$
BEGIN
    EXECUTE format('GRANT EXECUTE ON FUNCTION web_push_tenant_routable(text) TO %I', session_user);
END
$$;
