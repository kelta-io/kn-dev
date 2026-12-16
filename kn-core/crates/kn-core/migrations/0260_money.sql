-- Kelta Next core schema 0260 (kn-dev spec p10/03): `currency` is the `currencies` config type
-- (ISO 4217 rows with their exponents, seeded; a tenant adds its own), `fx_rate` the `fx-rates`
-- data collection (a rate per pair, source and period). Both are `root-write`: every binding reads,
-- only a root binding writes (spec p9/05 R26). A currency is deactivated, never deleted (R11),
-- and `exponent` is immutable: the pipeline's hooks say so; the `fx_rate` exclusion constraint is
-- the database's own guard (R13): no two rates of a pair and source cover a day twice.
CREATE EXTENSION IF NOT EXISTS btree_gist;

CREATE TABLE currency (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    code text NOT NULL CHECK (code ~ '^[A-Z]{3}$'),
    numeric_code text CHECK (numeric_code ~ '^[0-9]{3}$'),
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 200),
    symbol text CHECK (char_length(symbol) <= 10),
    exponent integer NOT NULL CHECK (exponent BETWEEN 0 AND 8),
    active boolean NOT NULL DEFAULT true,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, code)
);
ALTER TABLE currency ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY currency FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON currency FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
CREATE POLICY org_root_write_insert ON currency AS RESTRICTIVE FOR INSERT TO SESSION_USER
    WITH CHECK (false);
CREATE POLICY org_root_write_update ON currency AS RESTRICTIVE FOR UPDATE TO SESSION_USER
    USING (false) WITH CHECK (false);
CREATE POLICY org_root_write_delete ON currency AS RESTRICTIVE FOR DELETE TO SESSION_USER
    USING (false);

CREATE TABLE fx_rate (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    base text NOT NULL CHECK (base ~ '^[A-Z]{3}$'),
    quote text NOT NULL CHECK (quote ~ '^[A-Z]{3}$' AND quote <> base),
    rate numeric(28,12) NOT NULL CHECK (rate > 0),
    source text NOT NULL CHECK (char_length(source) BETWEEN 1 AND 50),
    valid_from date NOT NULL,
    valid_to date,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    -- The one range key of `fx-rates` (spec p2/48, p10/03 R13): `{key: [base, quote, source],
    -- from: validFrom, to: validTo, scope: tenant}`, named as kn-db's `names::range_key` computes it.
    CONSTRAINT rk_fx_rate_a3a70d785d50 EXCLUDE USING gist (
        tenant_id WITH =, base WITH =, quote WITH =, source WITH =,
        daterange(valid_from, valid_to, '[]') WITH &&)
);
ALTER TABLE fx_rate ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY fx_rate FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON fx_rate FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
CREATE POLICY org_root_write_insert ON fx_rate AS RESTRICTIVE FOR INSERT TO SESSION_USER
    WITH CHECK (false);
CREATE POLICY org_root_write_update ON fx_rate AS RESTRICTIVE FOR UPDATE TO SESSION_USER
    USING (false) WITH CHECK (false);
CREATE POLICY org_root_write_delete ON fx_rate AS RESTRICTIVE FOR DELETE TO SESSION_USER
    USING (false);

-- Kn-dev spec p10/03 R2: a MONEY field's currency rule and bounds (`money.v1`: fixed or variable currency, minor-unit bounds).
ALTER TABLE field ADD COLUMN money jsonb;
