-- Kn-dev spec p10/15 R27, R28: a collection and a field may be deprecated. The tenant's OpenAPI
-- document marks the operations and the property `deprecated`; nothing else changes.
ALTER TABLE collection ADD COLUMN deprecated boolean;
ALTER TABLE field ADD COLUMN deprecated boolean;
