-- P7.03: a data-only import into an existing, suspended tenant uses the same journal. `new` runs
-- keep their stages; a `configured` run also holds the digest of the target configuration its
-- plan was approved for, and the phase and ordinal its batches have reached. A batch's rows,
-- receipts and cursor commit together, so a killed import resumes where it stopped. An abandoned
-- run is final: its tenant can only be decommissioned.
ALTER TABLE legacy_migration_run
    ADD COLUMN target_kind text NOT NULL DEFAULT 'new' CHECK (target_kind IN ('new', 'configured')),
    ADD COLUMN configuration_digest bytea CHECK (octet_length(configuration_digest) = 32),
    ADD COLUMN import_phase text CHECK (import_phase IN ('IDENTITY', 'ROWS', 'LINKS', 'DERIVED', 'DONE')),
    ADD COLUMN import_cursor bigint CHECK (import_cursor >= 0),
    DROP CONSTRAINT legacy_migration_run_stage_check,
    ADD CONSTRAINT legacy_migration_run_stage_check CHECK (
        stage IN ('CLAIMED', 'PROVISIONED', 'MAPPED', 'VERIFIED')
        OR (stage = 'ABANDONED' AND target_kind = 'configured')
    ),
    ADD CONSTRAINT legacy_migration_run_configured CHECK (
        (target_kind = 'configured') = (configuration_digest IS NOT NULL)
        AND (target_kind = 'configured') = (import_phase IS NOT NULL)
        AND (target_kind = 'configured') = (import_cursor IS NOT NULL)
    );
