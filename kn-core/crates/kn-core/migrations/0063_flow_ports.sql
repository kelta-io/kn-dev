-- Kelta Next core schema 0058 (kn-dev spec p3/10 C2, C3): port tools and the call id.
-- `flow-tools.owner` names who runs a tool: `core`, or `module:<id>` for a port, whose engine
-- calls that module's flow tool port; the `flow-tools` hook checks it, never a CHECK, and the
-- loader writes each package row's value. `flow_run.call_id` names the run's visit of its
-- current task state: made by the visit's first attempt, kept across the state's Retry attempts
-- and a crash resume, cleared when the run moves to a state or ends, so a loop or a retried run
-- makes a new one. A port tool receives it as `callId`, its idempotency key.
ALTER TABLE flow_tool ADD COLUMN owner text;
ALTER TABLE flow_run ADD COLUMN call_id uuid;
