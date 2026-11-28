-- Kn-dev spec ops/ui-portability R1, R2: where a component runs and which renderers draw it.
-- Both are null on a code-only descriptor; a placed module descriptor may omit them until
-- p4/16, and readers take an omitted pair as runtime and web (R4a).
ALTER TABLE component ADD COLUMN surface text CHECK (surface IN ('runtime', 'authoring'));
ALTER TABLE component ADD COLUMN renderers jsonb CHECK (renderers IS NULL OR jsonb_typeof(renderers) = 'array');
