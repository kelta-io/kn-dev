-- Kelta Next core schema 0064 (kn-dev spec p3/12 C9): the record timeline titles an `entries`
-- source from copy. `title_message` is a `ui-messages` key of area `app`, `title_variant` the
-- enum attribute whose value picks `<title_message>.<value>`, and `detail_field` the attribute
-- shown as an entry's second line. Packages write the rows; the columns are nullable.

ALTER TABLE activity_source ADD COLUMN title_message text;
ALTER TABLE activity_source ADD COLUMN title_variant text;
ALTER TABLE activity_source ADD COLUMN detail_field text;
