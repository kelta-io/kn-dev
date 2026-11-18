-- Kn-dev spec p5/17 C20: a native platform-tier distribution module's seeder writes its derived
-- module routes into `edge_route` under the owner `module:<module id>` (the owner kn-routes
-- accepts besides a package name), in the version's transaction; a withdrawal deletes them.
ALTER TABLE edge_route DROP CONSTRAINT edge_route_owner_check;
ALTER TABLE edge_route ADD CONSTRAINT edge_route_owner_check
    CHECK (owner ~ '^[a-z][a-z0-9-]{0,63}$' OR owner ~ '^module:[a-z][a-z0-9-]{1,62}$');
