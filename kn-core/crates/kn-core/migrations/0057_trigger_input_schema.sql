-- Kelta Next core schema 0057 (spec p3/13 C10, D6): `trigger-types.inputSchemaAllowed`. Whether a
-- flow of the type may declare `inputSchema` is catalog data, read by the `flows` save check; the
-- loader writes each package row's value.
ALTER TABLE trigger_type ADD COLUMN input_schema_allowed boolean NOT NULL DEFAULT false;
