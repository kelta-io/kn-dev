-- The `fields` attribute `inverseName` (kn-dev spec p2/03 → Inverse name contract): the name of
-- the to-many relationship a reference field gives its target collection. Nullable, no default:
-- an existing field has none. Config, so a change writes a version and a ConfigChanged like
-- every `fields` attribute; the uniqueness rules are the fields hook's (a tenant's inverse
-- names) and the package check's (core's).

ALTER TABLE field ADD COLUMN inverse_name text;
