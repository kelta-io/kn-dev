-- Kelta Next core schema 0080 (kn-dev spec p4/07 C8, C13): port calls through core's broker.
--
-- `requires` is the consent record's list of the ports the install requires, `{port, version,
-- optional}` as the plan showed them: `POST /api/port-calls` admits a port only when the
-- install's last apply lists it (the consent, never the manifest alone). An apply before this
-- migration consented to no port call; a later apply writes the list.
--
-- `POST /api/port-calls` takes one request of the install's per-minute budget
-- `modules.ports.max-calls-per-minute`, in the same one-statement upsert as the other budgets of
-- 0074 and 0078, so two replicas share the count.
ALTER TABLE tenant_module_apply
    ADD COLUMN requires jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(requires) = 'array');

ALTER TABLE tenant_module_budget
    ADD COLUMN port_calls integer NOT NULL DEFAULT 0 CHECK (port_calls >= 0),
    ADD COLUMN port_calls_started_at timestamptz NOT NULL DEFAULT now();
