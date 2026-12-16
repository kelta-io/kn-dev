-- Kelta Next core schema 0290 (kn-dev spec p10/04): ledgers and number series.
--
-- 1. `collection.ledger`: a user collection's ledger attribute (`ledger.v1`), null for none.
-- 2. The trigger functions of a ledger table (R2, R9). `DdlOp::CreateLedgerGuards` attaches them
--    to each ledger table; no role is exempt. Both raise SQLSTATE P0001 with a fixed message that
--    kn-db maps to `409 LEDGER_APPEND_ONLY` and `409 LEDGER_UNBALANCED`.
-- 3. `auto_number_counter.scope_key` (R25): one counter per scope value; '' is the unscoped one.
ALTER TABLE collection ADD COLUMN ledger jsonb;

CREATE FUNCTION kn_ledger_append_only() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'kn.ledger.append_only' USING ERRCODE = 'P0001';
END
$$;

-- The deferred balance check of one row's group: every currency of the posting key's rows at the
-- row's node sums to zero. TG_ARGV: the amount column, its currency column, the posting key column.
-- A row with no posting key is a group of one and never balances (R9).
CREATE FUNCTION kn_ledger_balanced() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    unbalanced boolean;
    key_value text;
BEGIN
    EXECUTE format('SELECT ($1).%I', TG_ARGV[2]) INTO key_value USING NEW;
    IF key_value IS NULL THEN
        RAISE EXCEPTION 'kn.ledger.unbalanced' USING ERRCODE = 'P0001';
    END IF;
    EXECUTE format(
        'SELECT EXISTS (SELECT 1 FROM %I.%I WHERE tenant_id = $1 AND org_node_id = $2 AND %I = $3 '
        'GROUP BY %I HAVING sum(%I) <> 0)',
        TG_TABLE_SCHEMA, TG_TABLE_NAME, TG_ARGV[2], TG_ARGV[1], TG_ARGV[0])
        INTO unbalanced USING NEW.tenant_id, NEW.org_node_id, key_value;
    IF unbalanced THEN
        RAISE EXCEPTION 'kn.ledger.unbalanced' USING ERRCODE = 'P0001';
    END IF;
    RETURN NULL;
END
$$;

ALTER TABLE auto_number_counter ADD COLUMN scope_key text NOT NULL DEFAULT '';
ALTER TABLE auto_number_counter DROP CONSTRAINT auto_number_counter_pkey;
ALTER TABLE auto_number_counter ADD PRIMARY KEY (tenant_id, field_id, scope_key);
