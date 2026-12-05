-- Kn-dev spec p8/13: a field's `applicableWhen`, a BOOLEAN formula over its record. While it is
-- false or blank the field does not apply and must be empty; `required` holds only while it
-- applies (core-metadata `conditions`, write stage 8a′).
ALTER TABLE field ADD COLUMN applicable_when text;
