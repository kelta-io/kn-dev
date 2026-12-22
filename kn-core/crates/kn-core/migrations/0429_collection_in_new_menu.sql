-- Kn-dev spec p8/27 R10: whether a collection is offered in the app's New menu. Off by default; an
-- admin ticks it (the collection wizard sends it ticked). Nothing is in production: no backfill.
ALTER TABLE collection ADD COLUMN in_new_menu boolean;
