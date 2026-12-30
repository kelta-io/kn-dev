-- Kelta Next core schema 0445 (kn-dev spec p8/41 R27): the `title` of a module's OAuth resource
-- route, beside its derived route. The edge's route never carries it: core alone reads it, for the
-- consent page of an application that asks for that route. Only the routes contributor writes it,
-- from the checked file.
ALTER TABLE tenant_module_route ADD COLUMN title text
    CHECK (char_length(title) BETWEEN 1 AND 80);
