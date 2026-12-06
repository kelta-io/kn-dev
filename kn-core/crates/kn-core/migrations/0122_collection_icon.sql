-- Kn-dev spec p8/14 R10: a collection's optional icon, a name of the icon set (kn-protocol
-- `ui/icons/icon-names.json`), checked on write by core-metadata's icon check (R4).
ALTER TABLE collection ADD COLUMN icon text;
