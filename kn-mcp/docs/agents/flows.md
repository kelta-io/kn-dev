# Flows

Config types: `flows`, `flow-tools`, `scheduled-jobs`. Read each schema with
`describe_config_type` (or `kn://config-types/{type}`) before you write one.

## A flow

A flow is a trigger and a state machine. Its natural key is its `name`; it has a `displayName`,
`active`, `trigger` and `definition`, and may declare `inputSchema`, `outputSchema`, `runAs`,
`timeoutSeconds`, `stepLogging` and `signals`.

- **Trigger**: `{type, config}`. `type` is a trigger type: `manual`, `webhook`, `event` or
  `record`. Each run starts with the state `{input, trigger, run}`: read the trigger's data as
  `$.input.<key>`, never `$.<key>`.
- **Definition**: `startAt` names the first state; `states` maps names to states. Every state is
  reachable from `startAt`, and every state that does not end has exactly one of `next` and
  `end: true`.
- **States**: `task` (calls a flow tool by `tool`, with `parameters`), `choice` (rules on values,
  then `default`), `pass`, `wait` (seconds, a timestamp or a named signal), `parallel` (branches),
  `map` (an iterator over a list), `succeed`, `fail`. A `task` may `retry` and `catch` errors.
- **Dynamic values**: a parameter key ending in `.$` takes a JSONPath query of the state, such as
  `"recordId.$": "$.input.id"`.

The engine checks the whole definition on save, and its errors point at the member to fix
(`/data/attributes/items/<n>/content/definition/states/...`).

## Why a saved flow is inactive

Starting and stopping automation is the person's act, not an agent's. A flow or a scheduled job
you write is saved **inactive** (`active: false`). A plan of one with `active: true` reports it in
`unwritable` with `reason: "activation-needs-session"`, and its apply is refused before any
write: plan it with `active: false`, then tell the person to review and activate it in the app.
Turning a running flow or schedule off is a destructive step, so it needs the person's approval
(kn://docs/configuration).

## Flow tools and scheduled jobs

- `flow-tools`: what a `task` state calls. A tenant writes only tools of kind `flow` (a flow
  called as a subflow); the others are shipped by the platform and modules.
- `scheduled-jobs`: a cron schedule that starts a flow; saved inactive like a flow.

Running a flow, reading its runs and approvals are other tools, not configuration.
