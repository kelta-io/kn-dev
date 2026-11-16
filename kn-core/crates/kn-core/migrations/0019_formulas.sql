-- Formula definitions are metadata only. No user output column is allocated.
ALTER TABLE field ADD COLUMN formula jsonb;
ALTER TABLE field_type ADD COLUMN computed boolean NOT NULL DEFAULT false;
ALTER TABLE field_type ALTER COLUMN storage_type DROP NOT NULL;
ALTER TABLE field_type ADD CONSTRAINT field_type_computed_storage
    CHECK ((computed AND storage_type IS NULL) OR (NOT computed AND storage_type IS NOT NULL));
