-- Spec p2/36 (bundles): an apply log row names the bundle it installed, and an apply whose
-- config committed while its seed records failed is `partial` (R18).
ALTER TABLE config_apply DROP CONSTRAINT config_apply_outcome_check;
ALTER TABLE config_apply ADD CONSTRAINT config_apply_outcome_check
    CHECK (outcome IN ('applied', 'partial', 'failed'));
ALTER TABLE config_apply ADD COLUMN bundle_name text CHECK (char_length(bundle_name) <= 63);
ALTER TABLE config_apply ADD COLUMN bundle_version text CHECK (char_length(bundle_version) <= 64);
ALTER TABLE config_apply ADD CONSTRAINT config_apply_bundle_check
    CHECK ((bundle_name IS NULL) = (bundle_version IS NULL));
