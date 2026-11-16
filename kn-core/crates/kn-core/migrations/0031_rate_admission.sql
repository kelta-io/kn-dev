-- Kelta Next core schema 0031 (spec p2/18): the durable rate admission ledger. Nothing here needs
-- the clock provider: `kn rate-admission install` is the step that makes finite admission work.
-- `rate_install_marker` is the history: it is outside the ledger tables and no code deletes it.

CREATE TABLE rate_install_marker (
    id uuid PRIMARY KEY,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX rate_install_marker_one ON rate_install_marker ((true));

-- The ledger's one authority. `state` ACTIVE admits; RECOVERING is the unknown-clock drain, and
-- `guest_open` false keeps guest heads closed after members reopen (technical closure, Guest stage).
CREATE TABLE rate_authority (
    id uuid PRIMARY KEY,
    ledger_generation uuid NOT NULL,
    state text NOT NULL CHECK (state IN ('ACTIVE', 'RECOVERING')),
    clock_epoch uuid NOT NULL,
    domain_id text NOT NULL,
    boot_id text NOT NULL,
    authority_term bigint NOT NULL,
    last_tick bigint NOT NULL,
    guest_open boolean NOT NULL DEFAULT true,
    recovery_generation uuid,
    recovery_reason text,
    anchor_tick bigint,
    guest_anchor_tick bigint,
    drift_ppm bigint,
    scan_complete boolean NOT NULL DEFAULT false,
    scan_ip_cursor text,
    scan_tenant_cursor uuid,
    scan_key_cursor text,
    heads_scanned bigint NOT NULL DEFAULT 0,
    member_horizon_ns bigint NOT NULL DEFAULT 0,
    guest_horizon_ns bigint NOT NULL DEFAULT 0,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX rate_authority_one ON rate_authority ((true));

-- An edge incarnation's context; a FENCED row is the tombstone that outlives replay exposure.
CREATE TABLE rate_context (
    id uuid PRIMARY KEY,
    incarnation_id uuid NOT NULL UNIQUE,
    clock_epoch uuid NOT NULL,
    state text NOT NULL CHECK (state IN ('LIVE', 'FENCED')),
    expires_tick bigint NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX rate_context_state ON rate_context (state, expires_tick);

-- The global-IP realm: infrastructure storage under a labelled PlatformTx, no tenant.
CREATE TABLE rate_ip_realm (
    id uuid PRIMARY KEY,
    context_id uuid NOT NULL UNIQUE REFERENCES rate_context (id) ON DELETE CASCADE,
    closed_through bigint NOT NULL DEFAULT 0,
    highest bigint NOT NULL DEFAULT 0,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE rate_ip_head (
    id uuid PRIMARY KEY,
    key_hash text NOT NULL UNIQUE CHECK (char_length(key_hash) = 64),
    key_kind text NOT NULL CHECK (key_kind IN ('generic-ip', 'login-ip', 'pat-ip')),
    clock_epoch uuid NOT NULL,
    tat_ns bigint,
    last_tick bigint NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX rate_ip_head_idle ON rate_ip_head (tat_ns);

CREATE TABLE rate_ip_receipt (
    id uuid PRIMARY KEY,
    context_id uuid NOT NULL REFERENCES rate_context (id) ON DELETE CASCADE,
    sequence bigint NOT NULL,
    fingerprint text NOT NULL,
    decision jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (context_id, sequence)
);

-- The tenant realms: tenant tables, written in the target tenant's TenantTx. A context id here is
-- a value and not a reference: RLS would hide the FK check's parent from a TenantTx.
CREATE TABLE rate_tenant_realm (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    context_id uuid NOT NULL,
    closed_through bigint NOT NULL DEFAULT 0,
    highest bigint NOT NULL DEFAULT 0,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, context_id)
);

CREATE TABLE rate_tenant_head (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    key_hash text NOT NULL CHECK (char_length(key_hash) = 64),
    key_kind text NOT NULL CHECK (key_kind IN ('tenant', 'user', 'guest-calls', 'guest-records')),
    clock_epoch uuid NOT NULL,
    tat_ns bigint,
    last_tick bigint NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, key_hash)
);
CREATE INDEX rate_tenant_head_idle ON rate_tenant_head (tat_ns);

CREATE TABLE rate_tenant_receipt (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    context_id uuid NOT NULL,
    sequence bigint NOT NULL,
    fingerprint text NOT NULL,
    decision jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, context_id, sequence)
);

DO $$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['rate_tenant_realm', 'rate_tenant_head', 'rate_tenant_receipt'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', t);
        EXECUTE format(
            'CREATE POLICY tenant_isolation ON %I FOR ALL '
            'USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()), '
            'NULLIF(current_setting(''app.current_tenant_id'', true), '''')::uuid)) '
            'WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()), '
            'NULLIF(current_setting(''app.current_tenant_id'', true), '''')::uuid))', t);
    END LOOP;
    FOREACH t IN ARRAY ARRAY['rate_install_marker', 'rate_authority', 'rate_context', 'rate_ip_realm',
                             'rate_ip_head', 'rate_ip_receipt'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', t);
    END LOOP;
END
$$;

-- The guards (security review → lock order): transaction-scoped advisory locks, class `knra` for
-- the authority (key 1) and contexts, class `knrp` for policy (key 0 platform, else the tenant).
-- Every admission holds them shared; recovery, fencing and a policy write hold them exclusive.
CREATE FUNCTION rate_guard_key(id uuid) RETURNS integer
    LANGUAGE sql IMMUTABLE
    SET search_path = pg_catalog
AS $$ SELECT hashtext(id::text) $$;

-- The one narrow read a TenantTx has of platform rate state (security review → the seam). It takes
-- the shared guards in order, reads nothing a caller may choose, and answers one row.
CREATE FUNCTION rate_admission_gate(p_context uuid, p_tenant uuid)
    RETURNS TABLE (
        authority_state text,
        guest_open boolean,
        clock_epoch uuid,
        domain_id text,
        boot_id text,
        authority_term bigint,
        last_tick bigint,
        context_state text,
        context_epoch uuid,
        context_expires_tick bigint
    )
    LANGUAGE plpgsql VOLATILE SECURITY DEFINER
    SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_tenant IS DISTINCT FROM NULLIF(current_setting('app.current_tenant_id', true), '')::uuid THEN
        RAISE EXCEPTION 'rate gate: the tenant is not the binding' USING ERRCODE = '42501';
    END IF;
    SET LOCAL synchronous_commit = on;
    SET LOCAL lock_timeout = '5s';
    PERFORM pg_advisory_xact_lock_shared(1802400353, 1);
    PERFORM pg_advisory_xact_lock_shared(1802400353, rate_guard_key(p_context));
    PERFORM pg_advisory_xact_lock_shared(1802400368, 0);
    IF p_tenant IS NOT NULL THEN
        PERFORM pg_advisory_xact_lock_shared(1802400368, rate_guard_key(p_tenant));
    END IF;
    RETURN QUERY
        SELECT a.state, a.guest_open, a.clock_epoch, a.domain_id, a.boot_id, a.authority_term, a.last_tick,
               c.state, c.clock_epoch, c.expires_tick
          FROM rate_authority a
          LEFT JOIN rate_context c ON c.id = p_context;
END
$$;

-- The effective values of the rate keys for one context, resolved as kn-settings resolves them:
-- tenant, tier (the edition's, else `tenancy.default-tier`), platform, default. Read under the
-- guards, in the admission transaction, never from a cached view.
CREATE FUNCTION rate_admission_settings(p_tenant uuid, p_keys text[])
    RETURNS TABLE (key text, found boolean, value jsonb)
    LANGUAGE plpgsql STABLE SECURITY DEFINER
    SET search_path = pg_catalog, public
AS $$
DECLARE
    bound uuid := NULLIF(current_setting('app.current_tenant_id', true), '')::uuid;
    edition_code text;
    tier_found uuid;
BEGIN
    IF p_tenant IS DISTINCT FROM bound THEN
        RAISE EXCEPTION 'rate settings: the tenant is not the binding' USING ERRCODE = '42501';
    END IF;
    IF EXISTS (SELECT 1 FROM unnest(p_keys) k
                WHERE k NOT LIKE 'quota.%' AND k NOT LIKE 'edge.rate-limit.%'
                  AND k NOT LIKE 'identity.rate-limit.%') THEN
        RAISE EXCEPTION 'rate settings: not a rate key' USING ERRCODE = '42501';
    END IF;
    IF p_tenant IS NOT NULL THEN
        SELECT NULLIF(upper(btrim(t.edition)), '') INTO edition_code FROM tenant t WHERE t.id = p_tenant;
        SELECT r.id INTO tier_found FROM tier r WHERE upper(r.code) = edition_code;
        IF tier_found IS NULL THEN
            SELECT r.id INTO tier_found
              FROM tier r
             WHERE upper(r.code) = (
                   SELECT upper(btrim(COALESCE(
                              (SELECT v.value FROM setting_platform_value v
                                WHERE v.scope = 'platform' AND v.key = 'tenancy.default-tier'),
                              d.default_value) #>> '{}'))
                     FROM setting_definition d WHERE d.key = 'tenancy.default-tier');
        END IF;
    END IF;
    RETURN QUERY
        SELECT k::text,
               d.key IS NOT NULL,
               COALESCE(
                   (SELECT v.value FROM setting_value v WHERE v.tenant_id = p_tenant AND v.scope = 'tenant' AND v.key = k),
                   (SELECT v.value FROM setting_platform_value v
                     WHERE v.scope = 'tier' AND v.tier_id = tier_found AND v.key = k),
                   (SELECT v.value FROM setting_platform_value v WHERE v.scope = 'platform' AND v.key = k),
                   d.default_value)
          FROM unnest(p_keys) k
          LEFT JOIN setting_definition d ON d.key = k;
END
$$;

REVOKE ALL ON FUNCTION rate_admission_gate(uuid, uuid) FROM PUBLIC;
REVOKE ALL ON FUNCTION rate_admission_settings(uuid, text[]) FROM PUBLIC;
DO $$
BEGIN
    EXECUTE format('GRANT EXECUTE ON FUNCTION rate_admission_gate(uuid, uuid) TO %I', session_user);
    EXECUTE format('GRANT EXECUTE ON FUNCTION rate_admission_settings(uuid, text[]) TO %I', session_user);
END
$$;

-- A policy write serializes against admission (spec p2/18 → Current policy and transitions).
CREATE FUNCTION rate_policy_guard() RETURNS trigger
    LANGUAGE plpgsql
    SET search_path = pg_catalog, public
AS $$
DECLARE
    setting text := CASE TG_OP WHEN 'DELETE' THEN OLD.key ELSE NEW.key END;
BEGIN
    IF setting LIKE 'quota.%' OR setting LIKE 'edge.rate-limit.%' OR setting LIKE 'identity.rate-limit.%'
       OR setting = 'tenancy.default-tier' THEN
        IF TG_TABLE_NAME = 'setting_value' THEN
            PERFORM pg_advisory_xact_lock(1802400368, rate_guard_key(
                CASE TG_OP WHEN 'DELETE' THEN OLD.tenant_id ELSE NEW.tenant_id END));
        ELSE
            PERFORM pg_advisory_xact_lock(1802400368, 0);
        END IF;
    END IF;
    IF TG_OP = 'DELETE' THEN
        RETURN OLD;
    END IF;
    RETURN NEW;
END
$$;

-- A tenant's edition decides its tier, so changing it changes that tenant's policy.
CREATE FUNCTION rate_edition_guard() RETURNS trigger
    LANGUAGE plpgsql
    SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM pg_advisory_xact_lock(1802400368, rate_guard_key(NEW.id));
    RETURN NEW;
END
$$;
CREATE TRIGGER tenant_edition_rate_policy BEFORE UPDATE OF edition ON tenant
    FOR EACH ROW WHEN (OLD.edition IS DISTINCT FROM NEW.edition) EXECUTE FUNCTION rate_edition_guard();
CREATE TRIGGER setting_value_rate_policy BEFORE INSERT OR UPDATE OR DELETE ON setting_value
    FOR EACH ROW EXECUTE FUNCTION rate_policy_guard();
CREATE TRIGGER setting_platform_value_rate_policy BEFORE INSERT OR UPDATE OR DELETE ON setting_platform_value
    FOR EACH ROW EXECUTE FUNCTION rate_policy_guard();
