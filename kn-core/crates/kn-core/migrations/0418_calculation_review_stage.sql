-- Tenant review takes place after the engine settles a calculation. Keep the engine's own status
-- and its scheduler predicates fixed while a tenant-defined stage is in progress.
ALTER TABLE calculation_run ADD COLUMN review_stage text CHECK (
    review_stage IS NULL OR char_length(review_stage) BETWEEN 1 AND 50
);
