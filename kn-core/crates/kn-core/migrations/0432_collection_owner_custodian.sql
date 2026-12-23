-- A profile may administer owner-scoped rows only in a granted collection.
-- NULL is the legacy, non-custodial grant; existing grants retain their scope.
ALTER TABLE profile_object_permission ADD COLUMN IF NOT EXISTS owner_custodian boolean;
