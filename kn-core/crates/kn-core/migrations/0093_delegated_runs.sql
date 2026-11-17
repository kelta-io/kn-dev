-- Kn-dev spec p5/01 C21: a run a delegated request started names the module install's service
-- principal beside its actor, and every step of it is decided two-sided with that install's
-- delegation profile.
ALTER TABLE flow_run ADD COLUMN actor_via uuid;
