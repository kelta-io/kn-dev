-- Kn-dev spec p10/09 R7-R10, R43: a collection's wire id prefix, three lowercase letters, unique in
-- the tenant over every collection row, user and system. A system collection's comes from its
-- package definition (the loader writes it). A user collection of an existing (dev or test) database
-- is filled once here: the first three letters of its name, then the next free combination in
-- alphabetical order. No stored id changes.
ALTER TABLE collection ADD COLUMN id_prefix text;

DO $$
DECLARE
    row_ record;
    candidate text;
    letters text;
    a int; b int; c int;
BEGIN
    FOR row_ IN SELECT id, tenant_id, name FROM collection WHERE id_prefix IS NULL ORDER BY tenant_id, created_at, id LOOP
        letters := rpad(regexp_replace(row_.name, '[^a-z]', '', 'g'), 3, 'x');
        candidate := left(letters, 3);
        IF EXISTS (SELECT 1 FROM collection WHERE tenant_id = row_.tenant_id AND id_prefix = candidate) THEN
            candidate := NULL;
            FOR a IN 0..25 LOOP
                FOR b IN 0..25 LOOP
                    FOR c IN 0..25 LOOP
                        candidate := chr(97 + a) || chr(97 + b) || chr(97 + c);
                        EXIT WHEN NOT EXISTS (SELECT 1 FROM collection WHERE tenant_id = row_.tenant_id AND id_prefix = candidate);
                        candidate := NULL;
                    END LOOP;
                    EXIT WHEN candidate IS NOT NULL;
                END LOOP;
                EXIT WHEN candidate IS NOT NULL;
            END LOOP;
        END IF;
        UPDATE collection SET id_prefix = candidate WHERE id = row_.id;
    END LOOP;
END $$;

ALTER TABLE collection ALTER COLUMN id_prefix SET NOT NULL;
ALTER TABLE collection ADD CONSTRAINT collection_id_prefix_shape CHECK (id_prefix ~ '^[a-z]{3}$');
ALTER TABLE collection ADD UNIQUE (tenant_id, id_prefix);
