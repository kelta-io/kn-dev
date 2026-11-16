-- The edge's route registry and route policies (spec p1/10 → Route registry contract, Route
-- check; X1). Three platform tables (RLS on, no policy: only a PlatformTx reads them). `migrate` is
-- their only writer in Phase 1 (the `edge-routes` and `edge-route-policies` steps); kn-edge reads
-- them through `GET /internal/edge-routes` and `GET /internal/edge-route-policies`. Contract:
-- docs/schema.md.

-- One row per route. `route` is the whole entry as kn-protocol `edge-route.v1` defines it (its
-- `id` and `owner` included); `route_id` and `owner` repeat them for the key and the per-owner
-- replace.
CREATE TABLE edge_route (
    id uuid PRIMARY KEY,
    route_id text NOT NULL UNIQUE CHECK (route_id ~ '^[a-z0-9][a-z0-9.-]{0,127}$'),
    owner text NOT NULL CHECK (owner ~ '^[a-z][a-z0-9-]{0,63}$'),
    route jsonb NOT NULL CHECK (
        jsonb_typeof(route) = 'object'
        AND route ->> 'id' = route_id
        AND route ->> 'owner' = owner
    ),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL
);
CREATE INDEX edge_route_owner ON edge_route (owner);

-- At most one row: the route table's version, bumped in the transaction of every change to
-- `edge_route`. No row means version 0: no `migrate` has written the table yet.
CREATE TABLE edge_route_version (
    id uuid PRIMARY KEY,
    version bigint NOT NULL CHECK (version > 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL
);
CREATE UNIQUE INDEX edge_route_version_one_row ON edge_route_version ((true));

-- At most one row: the platform Cedar policy set of the route check and its version, bumped with
-- every change to the text. No row means version 0.
CREATE TABLE edge_route_policy (
    id uuid PRIMARY KEY,
    version bigint NOT NULL CHECK (version > 0),
    policies text NOT NULL CHECK (char_length(policies) BETWEEN 1 AND 1048576),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL
);
CREATE UNIQUE INDEX edge_route_policy_one_row ON edge_route_policy ((true));

DO $$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['edge_route', 'edge_route_version', 'edge_route_policy'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE ONLY %I FORCE ROW LEVEL SECURITY', t);
    END LOOP;
END
$$;
