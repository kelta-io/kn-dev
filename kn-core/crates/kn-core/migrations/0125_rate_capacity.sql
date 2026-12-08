-- Kelta Next core schema 0125 (spec p2/18 → Ledger capacity): the global ledger-head and
-- receipt-slot caps, and the credential generation that lets the recovery pass reclaim tombstones.

-- How much of each cap is taken, in 16 stripes so cold keys of unrelated realms do not queue on one
-- row. A stripe holds a sixteenth of the cap: the sum never passes it, and nothing is evicted.
-- `heads` counts ledger heads, IP and tenant; `receipt-slots` counts 4096 slots for each realm, its
-- sequence window, so a realm can never hold more receipts than it took.
CREATE TABLE rate_capacity (
    id uuid PRIMARY KEY,
    kind text NOT NULL CHECK (kind IN ('heads', 'receipt-slots')),
    stripe integer NOT NULL CHECK (stripe >= 0 AND stripe < 16),
    used bigint NOT NULL DEFAULT 0 CHECK (used >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (kind, stripe)
);
ALTER TABLE rate_capacity ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY rate_capacity FORCE ROW LEVEL SECURITY;

-- The stripe of a head (its key hash) or a realm (its context and realm).
CREATE FUNCTION rate_capacity_stripe(stripe_key text) RETURNS integer
    LANGUAGE sql IMMUTABLE
    SET search_path = pg_catalog
AS $$ SELECT (hashtext(stripe_key)::bigint & 15)::integer $$;

-- Today's rows, counted once. Migrations run with nothing admitting.
INSERT INTO rate_capacity (id, kind, stripe, used)
SELECT gen_random_uuid(), k.kind, s.stripe, 0
  FROM (VALUES ('heads'), ('receipt-slots')) AS k (kind), generate_series(0, 15) AS s (stripe);
UPDATE rate_capacity c SET used = n.used
  FROM (SELECT rate_capacity_stripe(key_hash) AS stripe, count(*) AS used
          FROM (SELECT key_hash FROM rate_ip_head UNION ALL SELECT key_hash FROM rate_tenant_head) h
         GROUP BY 1) n
 WHERE c.kind = 'heads' AND c.stripe = n.stripe;
UPDATE rate_capacity c SET used = n.used
  FROM (SELECT rate_capacity_stripe(realm) AS stripe, count(*) * 4096 AS used
          FROM (SELECT context_id::text || ':ip' AS realm FROM rate_ip_realm
                UNION ALL SELECT context_id::text || ':' || tenant_id::text FROM rate_tenant_realm) r
         GROUP BY 1) n
 WHERE c.kind = 'receipt-slots' AND c.stripe = n.stripe;

-- Takes `each` of `kind`'s cap for every one of `stripe_keys`, stripe by stripe in order (the lock
-- order), or takes nothing and answers false: the caller's transaction then rolls back. The cap is
-- the platform value of its setting, else the definition's default; an unknown cap takes nothing.
-- A TenantTx reaches the platform counter only through this function (security review → the seam).
CREATE FUNCTION rate_capacity_take(p_kind text, p_stripe_keys text[], p_each bigint)
    RETURNS boolean
    LANGUAGE plpgsql VOLATILE SECURITY DEFINER
    SET search_path = pg_catalog, public
AS $$
DECLARE
    setting text := CASE p_kind
        WHEN 'heads' THEN 'rate.ledger.max-heads'
        WHEN 'receipt-slots' THEN 'rate.ledger.max-receipt-slots'
    END;
    cap bigint;
    share bigint;
    s integer;
    n bigint;
BEGIN
    IF setting IS NULL OR p_each <= 0 THEN
        RAISE EXCEPTION 'rate capacity: not a capacity' USING ERRCODE = '42501';
    END IF;
    SELECT (COALESCE((SELECT v.value FROM setting_platform_value v
                       WHERE v.scope = 'platform' AND v.key = setting),
                     d.default_value) #>> '{}')::bigint
      INTO cap
      FROM setting_definition d WHERE d.key = setting;
    IF cap IS NULL THEN
        RETURN false;
    END IF;
    share := cap / 16;
    FOR s, n IN
        SELECT rate_capacity_stripe(k), count(*) FROM unnest(p_stripe_keys) k GROUP BY 1 ORDER BY 1
    LOOP
        UPDATE rate_capacity SET used = used + n * p_each, updated_at = now()
         WHERE kind = p_kind AND stripe = s AND used + n * p_each <= share;
        IF NOT FOUND THEN
            RETURN false;
        END IF;
    END LOOP;
    RETURN true;
END
$$;
REVOKE ALL ON FUNCTION rate_capacity_take(text, text[], bigint) FROM PUBLIC;
DO $$
BEGIN
    EXECUTE format('GRANT EXECUTE ON FUNCTION rate_capacity_take(text, text[], bigint) TO %I', session_user);
END
$$;

-- Gives back what `rate_capacity_take` took, stripe by stripe in the same order. Only the recovery
-- pass calls it, in its own labelled PlatformTx, after it deleted the heads or realms.
CREATE FUNCTION rate_capacity_release(p_kind text, p_stripe_keys text[], p_each bigint)
    RETURNS void
    LANGUAGE plpgsql VOLATILE
    SET search_path = pg_catalog, public
AS $$
DECLARE
    s integer;
    n bigint;
BEGIN
    FOR s, n IN
        SELECT rate_capacity_stripe(k), count(*) FROM unnest(p_stripe_keys) k GROUP BY 1 ORDER BY 1
    LOOP
        UPDATE rate_capacity SET used = GREATEST(used - n * p_each, 0), updated_at = now()
         WHERE kind = p_kind AND stripe = s;
    END LOOP;
END
$$;
REVOKE ALL ON FUNCTION rate_capacity_release(text, text[], bigint) FROM PUBLIC;

-- The internal credential each context was created under (a SHA-256 of it, never the credential).
-- A RETIRED generation can create nothing again, so its fenced tombstones can be reclaimed: no
-- replay of an old create is admitted (security review → tombstones). NULL is a context from before
-- this migration: no generation is proved retired for it, so it is never reclaimed.
ALTER TABLE rate_context ADD COLUMN credential_generation text CHECK (char_length(credential_generation) = 64);

CREATE TABLE rate_credential_generation (
    id uuid PRIMARY KEY,
    generation text NOT NULL UNIQUE CHECK (char_length(generation) = 64),
    state text NOT NULL CHECK (state IN ('CURRENT', 'RETIRED')),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX rate_credential_generation_current ON rate_credential_generation ((true))
    WHERE state = 'CURRENT';
ALTER TABLE rate_credential_generation ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY rate_credential_generation FORCE ROW LEVEL SECURITY;
