-- Kn-dev spec p8/16: a field's `derive`, a formula over its record with named one-hop lookups.
-- Write stage 6c stores the field's value on create and whenever a write supplies a source
-- (core-metadata `derive`).
ALTER TABLE field ADD COLUMN derive jsonb;
