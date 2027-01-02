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

## A JavaScript step

The tool `script.run` runs JavaScript written in the step, for a computation that paths and choices
cannot say: a total, a reshaped payload, a built text. Prefer a `choice`, a formula field or
`record.aggregate` where one of them does the job.

```json
"Total": {
  "type": "task",
  "tool": "script.run",
  "parameters": {
    "source": "export default function (state) {\n  const lines = state.input.lines;\n  return { total: lines.reduce((sum, line) => sum + line.amount, 0) };\n}\n",
    "input.$": "$"
  },
  "resultPath": "$.total",
  "next": "Decide"
}
```

- `source` is one module with a **default export**: a function, or an async function, of one argument.
  Write it in the flow: `source.$` is refused.
- The argument is the step's `input`, and nothing else. `"input.$": "$"` passes the whole state.
- What it returns is the step's result, as JSON. **Set `resultPath`**: without it the result replaces
  the whole state.
- It only computes. There is no `import`, `fetch`, `require`, timer, `Intl`, file, secret or record
  access: read records with `record.query` in a step before it.
- Errors to `catch`: `Script.Failed` (it threw), `Script.InvalidResult` (the result has no JSON form),
  `Script.LimitExceeded` (fuel, memory, stack, input or output) and `Script.Disabled`.
- Try it first with `create_flow_script_evaluation`: `source` alone checks it, `source` and `input` run
  it once. Nothing is stored. A plan checks every script too.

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
