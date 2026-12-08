-- Kn-dev spec p8/14 R17: a field's `display` (field-display.v1): its value format, fixed icon,
-- value-to-flag binding, display rules and alignment. Read by every renderer through kn-ui-core;
-- checked on write by core-metadata `value_display`.
ALTER TABLE field ADD COLUMN display jsonb;

-- R24: a list view's `columnDisplay` (column-display.v1): per column, a field display that
-- overrides the field's own.
ALTER TABLE list_view ADD COLUMN column_display jsonb;
