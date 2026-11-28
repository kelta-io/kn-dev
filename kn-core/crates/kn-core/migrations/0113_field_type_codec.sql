-- Kn-dev spec ops/ui-portability R27, R29: a json field type may name a value codec (today only
-- `rich-text`, which RICH_TEXT names). Data in the field_type row, never a branch on a type key.
ALTER TABLE field_type ADD COLUMN codec text CHECK (codec IN ('rich-text'));
