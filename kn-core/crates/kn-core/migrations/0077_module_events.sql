-- Kelta Next core schema 0077 (kn-dev spec p4/05): module events.
--
-- `tenant_module_subscription` (C4) holds one row per (install, subscription key, event type,
-- collection) of an install's `http` subscriptions: the fan-out reads the rows that match an
-- event, joined to the install's `status`, so there is no registry and no cache. `collection` is
-- the collection name for a record entry and '' for any other catalog entry. Only the
-- subscriptions contributor writes it, in the apply's `TenantTx`: install and upgrade replace the
-- install's rows, uninstall deletes them (and the install's `ON DELETE CASCADE` would).
--
-- `tenant_module.deliveries_from` (C8) is the transaction time of the install and of every
-- enable: a delivery of an older event is dropped.
--
-- `event_type.owner` (C20) is `module:<id>` on a module's own rows and NULL on the
-- distribution's. A module row has no `payloadSchema` (its payload is typed by `inputSchema`), so
-- `payload_schema` becomes nullable.
--
-- `event_dead_letter` gains the install, the subscription key and the event type of a module
-- delivery's dead letter (C16), written by the delivery handler and NULL on every other
-- consumer's row. `tenant_module_dead_letter` is the view the system collection
-- `tenant-module-dead-letters` reads (C17): those rows only, never the body or the headers. It is
-- `security_invoker`, so the forced `tenant_isolation` policy of `event_dead_letter` applies to
-- whoever reads it.

CREATE TABLE tenant_module_subscription (
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    tenant_module_id uuid NOT NULL,
    key text NOT NULL CHECK (key ~ '^[a-z][a-z0-9-]{0,62}$'),
    event_type text NOT NULL CHECK (char_length(event_type) BETWEEN 1 AND 100),
    collection text NOT NULL,
    timeout_ms integer NOT NULL CHECK (timeout_ms BETWEEN 1 AND 30000),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, tenant_module_id, key, event_type, collection),
    FOREIGN KEY (tenant_id, tenant_module_id) REFERENCES tenant_module (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX tenant_module_subscription_match ON tenant_module_subscription (tenant_id, event_type, collection);

ALTER TABLE tenant_module_subscription ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY tenant_module_subscription FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON tenant_module_subscription FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
        NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
        NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

ALTER TABLE tenant_module ADD COLUMN deliveries_from timestamptz;

ALTER TABLE event_type
    ADD COLUMN owner text CHECK (owner ~ '^module:[a-z][a-z0-9-]{1,62}$'),
    ALTER COLUMN payload_schema DROP NOT NULL;

ALTER TABLE event_dead_letter
    ADD COLUMN tenant_module_id uuid,
    ADD COLUMN subscription text,
    ADD COLUMN event_type text;
CREATE INDEX event_dead_letter_tenant_module ON event_dead_letter (tenant_id, tenant_module_id)
    WHERE tenant_module_id IS NOT NULL;

CREATE VIEW tenant_module_dead_letter WITH (security_invoker = true) AS
    SELECT id, tenant_id, tenant_module_id, subscription, event_type, event_id::text AS event_id, deliveries, last_error,
        created_at, NULL::uuid AS created_by, created_at AS updated_at, NULL::uuid AS updated_by
    FROM event_dead_letter
    WHERE tenant_module_id IS NOT NULL;
-- The view is read-only: undo the default privileges' writes on it.
DO $$
BEGIN
    EXECUTE format('REVOKE INSERT, UPDATE, DELETE ON tenant_module_dead_letter FROM %I', session_user);
END
$$;
