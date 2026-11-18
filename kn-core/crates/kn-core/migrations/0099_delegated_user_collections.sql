-- Kn-dev spec p5/14 C5: a delegation profile's record actions on every user collection
-- (`permissions.delegated.userCollections`), as a JSON array of `read`, `create`, `edit` and
-- `delete`. The bundle compiles it into the delegation side; NULL when the version declares none.
-- Only a delegation profile holds it.
ALTER TABLE profile ADD COLUMN delegated_user_collections jsonb;
ALTER TABLE profile ADD CONSTRAINT profile_user_collections_are_delegated
    CHECK (delegated_user_collections IS NULL OR delegation);
ALTER TABLE profile ADD CONSTRAINT profile_user_collections_shape
    CHECK (delegated_user_collections IS NULL OR (
        jsonb_typeof(delegated_user_collections) = 'array'
        AND jsonb_array_length(delegated_user_collections) BETWEEN 1 AND 4
        AND delegated_user_collections <@ '["read", "create", "edit", "delete"]'::jsonb));
