-- Kelta Next core schema 0078 (kn-dev spec p4/05 C22): an install's publish rate.
--
-- `POST /api/module-events` takes one request of the install's per-minute budget
-- `modules.events.publish-max-per-minute`, in the same one-statement upsert as the health-check
-- and credential-read budgets of 0074, so two replicas share the count.
ALTER TABLE tenant_module_budget
    ADD COLUMN events_published integer NOT NULL DEFAULT 0 CHECK (events_published >= 0),
    ADD COLUMN events_published_started_at timestamptz NOT NULL DEFAULT now();
