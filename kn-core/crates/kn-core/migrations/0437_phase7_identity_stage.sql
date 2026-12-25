-- P7.01: separately journal the synthetic identity mapping stage on the existing tenant run.
-- The same run row is locked while mapping and independently verifying, and the receipt
-- commits with all writes. No field or stage authorizes real activation.
ALTER TABLE legacy_migration_run
    ADD COLUMN identity_plan_digest bytea,
    ADD COLUMN identity_stage text,
    ADD COLUMN identity_receipts jsonb,
    ADD CONSTRAINT legacy_migration_identity_commitment CHECK (
        (identity_plan_digest IS NULL AND identity_stage IS NULL AND identity_receipts IS NULL)
        OR
        (identity_plan_digest IS NOT NULL AND octet_length(identity_plan_digest) = 32
          AND identity_stage IS NOT NULL AND identity_stage IN ('MAPPED', 'VERIFIED')
          AND identity_receipts IS NOT NULL AND jsonb_typeof(identity_receipts) = 'array')
    );
