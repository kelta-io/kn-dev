-- P7.01: source audit provenance attached to the private migration record receipt.
-- Normal KN audit stamps remain native until the historical audit importer is implemented.
ALTER TABLE legacy_migration_identity ADD COLUMN source_provenance jsonb
    CHECK (source_provenance IS NULL OR (source_resource = 'record' AND jsonb_typeof(source_provenance) = 'object'));
