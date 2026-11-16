-- Kelta Next core schema 0027 (spec p2/21): a field's protection, fixed when it is created.
ALTER TABLE field
    ADD COLUMN encrypted boolean NOT NULL DEFAULT false,
    ADD COLUMN classification text;
