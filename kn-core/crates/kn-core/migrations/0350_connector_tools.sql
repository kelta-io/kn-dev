-- Kn-dev spec p10/16 R25: each operation of a connector is a derived `flow_tool` row of kind
-- `connector-operation`, written by core with its connector (the `api-operation` mechanism of
-- migration 0107). `flow_tool.connector` and `flow_tool.operation` name it; the row goes with its
-- connector. The `operation` column's pattern is the operation key's, as a connector checks it on
-- save.

ALTER TABLE flow_tool ADD COLUMN connector text CHECK (connector ~ '^[a-z][a-z0-9-]{0,39}$');
ALTER TABLE flow_tool DROP CONSTRAINT flow_tool_api_operation;
ALTER TABLE flow_tool ADD CONSTRAINT flow_tool_derived
    CHECK (((kind = 'api-operation') = (api IS NOT NULL))
           AND ((kind = 'connector-operation') = (connector IS NOT NULL))
           AND ((kind IN ('api-operation', 'connector-operation')) = (operation IS NOT NULL)));

-- R26: a request a flow task waits for (`await: true`) sends the signal `connector-result` to its
-- run when it becomes terminal; any other request sends none.
ALTER TABLE connector_request ADD COLUMN awaited boolean NOT NULL DEFAULT false;

-- R40: the coalesced `connector-inbound.refused` event names its window and its first event, so the
-- closed event at the window's end can point back to it.
ALTER TABLE connector_inbound_audit ADD COLUMN window_id uuid NOT NULL DEFAULT gen_random_uuid();
ALTER TABLE connector_inbound_audit ADD COLUMN first_event_id uuid NOT NULL DEFAULT gen_random_uuid();
