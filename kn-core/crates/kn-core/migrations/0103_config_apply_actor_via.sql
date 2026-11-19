-- Kn-dev spec p5/15 C9 (c): a delegated config apply names the install it acted through (the
-- install's service principal), served as the `actorVia` relationship of `config-applies`. NULL
-- for an apply that was not delegated.
ALTER TABLE config_apply ADD COLUMN actor_via_id uuid;
