-- Extended field types, unique constraints and map settings (spec p2/05): a field-types entry
-- gains its companions, its entry-level unique index and its json schema (Catalog entry
-- contract); a collection gains its composite unique constraints (Unique constraints contract). The entry
-- columns are nullable: the kernel defaults fill them on write, and the Phase 1 rows read as
-- unset. A collection without constraints has `[]`, served as `[]`.

ALTER TABLE field_type
    ADD COLUMN companions jsonb,
    ADD COLUMN "unique" boolean,
    ADD COLUMN schema jsonb;

ALTER TABLE collection
    ADD COLUMN unique_constraints jsonb NOT NULL DEFAULT '[]'::jsonb;

-- A setting definition may have no default (spec p2/05 → Map settings: `ui.map.*` name no
-- provider until an operator picks one); the generic store writes a JSON null as NULL.
ALTER TABLE setting_definition
    ALTER COLUMN default_value DROP NOT NULL;
