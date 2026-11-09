# Flows

A flow is a tenant's automation: a trigger, a state machine and how it runs (kn-dev spec p3/02).
This page covers what a save checks. Running flows is spec p3/03.

## Config types

| Type | Table | Who writes | What it is |
|---|---|---|---|
| `flows` | `flow` | `MANAGE_WORKFLOWS` | A flow: `name` (natural key), `displayName`, `description`, `active` (default `false`), `trigger`, `inputSchema`, `outputSchema`, `definition`, `runAs` (a user's email; an access attribute, spec p2/31 R21: a PAT sets or changes it only with the tenant's consent), `stepLogging` (`full`, `errors`, `none`), `timeoutSeconds`, `retentionDays` (1 to 3650), `layout` (the designer's, never read by the engine). |
| `flow-tools` | `flow_tool` | packages; a tenant only kind `flow` | What a `task` state calls: `key`, `kind` (`core`, `port`, `flow`; `module`, `api-operation`, `script` reserved), `inputSchema`, `outputSchema`, `errors`, `triggerTypes`, `timeoutSeconds`, `maxTimeoutSeconds`, `retry`, `idempotent`, `configEditor` (a `components` key), `flow` (kind `flow`). |
| `trigger-types` | `trigger_type` | packages only (read-only) | What starts a flow: `key`, `configSchema`, `requiresRunAs`, `runState`. The core package ships `manual`. |

Every save of a valid flow is a version in the metadata history (diff, revert); there is no
draft or publish step. kn-protocol owns the shapes: `flows/flow-definition.v1`,
`flows/flow-trigger.v1`, `catalogs/flow-tools.v1` and `catalogs/trigger-types.v1`, vendored under
`schemas/` by `scripts/vendor-protocol-schemas.sh`.

## What a save checks

`core_metadata::flows::Rules` (bound in `wiring.rs` before the reference guards) runs on every
`flows` write:

1. **Field checks, `400`** at the attribute's pointer with a constraint code:
   - `trigger` against `flow-trigger.v1`;
   - `trigger.type` names a `trigger-types` row, else `reference` at `/data/attributes/trigger/type`;
   - `trigger.config` against that row's `configSchema`, each violation at
     `/data/attributes/trigger/config/...`;
   - `inputSchema` and `outputSchema` are spec p1/04's subset, else `format`;
   - removing the `inputSchema` of a flow a subflow tool names is `flowInputSchemaMissing`;
   - `runAs` is a user's email: no user of the tenant with it is `reference`; with `active: true`
     and a trigger type that `requiresRunAs`, no `runAs` is `required` and a user that is not
     `ACTIVE` is `runAsInactive`.
   - `core_authz::run_as::RunAsCovered` (spec p3/06 C17 (c)): any write that leaves `runAs` naming
     another user needs the writer's profile to give every system permission, collection action
     and field visibility the target's profile gives in the compiled bundle, else
     `runAsNotPermitted`. The same profile passes; record-level access is not compared. Since the
     flow checks read users' email, status and profile (spec p2/24 §1), a profile that cannot read
     `users` writes no flow.
2. **Definition checks, `422`**, only when every field check passed: `core_flows::validate` with
   the tenant's tools and the `flows.definition.*` limits. Each problem is one error object with
   its `FLOW_*` code, its pointer under `/data/attributes/definition`, all at once, sorted by
   pointer. On an active flow, `core_flows::not_runnable` then refuses a task whose tool's kind has
   no engine yet (`FLOW_NOT_RUNNABLE`; subflow tools until p3/03).

`core_metadata::flows::ToolRules` runs on `flow-tools`: an API caller writes or deletes only kind
`flow` (any other is `403 FORBIDDEN`); a tenant-created key starts `tenant.`
(`toolKeyReserved`); a subflow tool sets no schemas (`toolSchemaFromFlow`) and names a flow with an
`inputSchema` (`flowInputSchemaMissing`). The reference guards answer a missing flow (`400
reference`) and keep a flow that a tool names (`409 IN_USE`). A duplicate flow name or tool key is
`400 unique`, like every config type's natural key.

## Language

`crates/core-flows` is the pure checker; it reads no database. kn-protocol's
`schemas/flows/flow-corpus.v1.json` (vendored) holds valid and invalid documents with their
expected codes and pointers, and `definition_schema_vectors` runs them.

- **Machine**: `startAt`, `states` (names `^[A-Za-z][A-Za-z0-9_-]{0,79}$`), optional `comment`.
  `startAt` must name a state (`FLOW_START_UNKNOWN`); every state must be reachable from it
  (`FLOW_STATE_UNREACHABLE`, checked only when the start exists).
- **States**: `task`, `choice`, `pass`, `wait`, `parallel`, `map`, `succeed`, `fail`. Another
  `type` is `FLOW_STATE_TYPE_UNKNOWN`; `wait` is `FLOW_STATE_TYPE_UNAVAILABLE` until p3/08. A
  non-terminal state has exactly one of `next` and `end` (`FLOW_STATE_EXIT`); every transition
  (`next`, a choice's rules and `default`, a catcher's `next`) names a state of its own machine
  (`FLOW_TARGET_UNKNOWN`). `parallel` branches and a `map` iterator are machines of their own.
- **Tasks**: `tool` names a `flow-tools` key (`FLOW_TOOL_UNKNOWN`) usable from the flow's trigger
  type (`FLOW_TOOL_NOT_USABLE`). With `parameters`, every required input is present as a literal
  or a `.$` key, no unknown member is sent where the schema closes the object, and each literal
  passes its property's schema (`FLOW_PARAMETERS_INVALID`, with `meta.constraint`). `.$` keys may
  sit at any depth: an object literal holding one is checked member by member against its
  property's schema. A literal the tool's `inputSchema` marks `x-kn-ref` is a reference of the
  flow (`parameters` carries `x-kn-schema-from` to the tool's `/inputSchema`): the reference guards
  answer a missing target `400 reference` at its pointer and keep the target (`409 IN_USE`). `timeoutSeconds`
  above the tool's `maxTimeoutSeconds` is `FLOW_LIMIT_EXCEEDED`.
- **Dynamic values** are keys ending `.$` whose value is one RFC 9535 query. `core_flows::paths`
  is the subset without filter selectors or functions (CTS cases in `src/paths/tests`); a query
  outside it is `FLOW_PATH_INVALID`. `resultPath`, `secondsPath`, `timestampPath`, a choice
  `variable` and `valuePath` must be singular (names and indexes only).
- **Retry and catch**: retriers (`errorEquals`, `maxRetries` default 3, `intervalSeconds` default
  1, `backoffRate` default 2.0, `maxIntervalSeconds`) and catchers (`errorEquals`, `next`,
  `resultPath` default `$.error`). `maxRetries` above `flows.definition.max-retry` is
  `FLOW_LIMIT_EXCEEDED`.
- **Choice rules**: `and`, `or`, `not`, or `{variable, operator, value | valuePath}` with
  `eq`, `ne`, `lt`, `le`, `gt`, `ge`, `matches`, `in`, `isPresent`, `isNull`.
- **Limits** (settings, platform, tier and tenant scope): `flows.definition.max-states` (200,
  every machine's states), `flows.definition.max-bytes` (262144, compact JSON; over it, nothing
  else is checked), `flows.definition.max-depth` (5, parallel and map nesting),
  `flows.definition.max-retry` (10). Each is `FLOW_LIMIT_EXCEEDED` with `meta.limit` and
  `meta.setting`.
- Anything else `flow-definition.v1` refuses is `FLOW_DEFINITION_INVALID` at the member.
