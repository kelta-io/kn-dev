# P3.02 — Flow definitions and the automation catalogs: `flows`, `flow-tools`, `trigger-types`

> **Status:** ✅ Built (2026-11-09). On a local all-in-one stack (`KN_PHASE=3`) the 15 cases of `acceptance/automation/tests/flow-definitions.spec.ts` passed (the wait case skips until p3/08), and the metadata-contract suite passed with the `flows` and `flow-tools` builders, except for the missing `credentials` builder, which belongs to slice p3/05. kn-core v0.36.0 was released with it, and `kn` pins kn-core v0.37.0 (kn-dev [#434](https://github.com/kelta-io/kn-dev/pull/434)). PRs: kn-protocol [#145](https://github.com/kelta-io/kn-protocol/pull/145), [#147](https://github.com/kelta-io/kn-protocol/pull/147), [#149](https://github.com/kelta-io/kn-protocol/pull/149), [#152](https://github.com/kelta-io/kn-protocol/pull/152), [#153](https://github.com/kelta-io/kn-protocol/pull/153), [#154](https://github.com/kelta-io/kn-protocol/pull/154); kn-core [#170](https://github.com/kelta-io/kn-core/pull/170); kn-dev [#425](https://github.com/kelta-io/kn-dev/pull/425). Spec reviewed (Craig, 2026-11-08: "i approve them all"; drafted 2026-11-08). Field errors follow the platform (2026-11-08): `400` at the
> field's pointer with a camelCase constraint code from `errors.yaml` → `constraints` (spec p2/08,
> p2/33, p2/34); `422` stays for checks inside `definition` (like spec p2/29's `VIEW_INVALID`) and
> for action refusals.
> **Repos:** kn-core (the `flows` config type and its validator, the `flow-tools` and
> `trigger-types` catalogs), kn-protocol (the flow definition schema and the catalogs, as spec text
> until Craig approves), kn-dev (`acceptance/automation/`) · **Extractor session:** the Phase 3
> planner session, 2026-11-08 · **Implementer session:** the p3/02 implementer session, 2026-11-08
> **Reference:** `kelta-io/kelta` at `f0d4278` — trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths are relative to the `kelta-io/kelta` checkout. `RC/` =
`kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/flow/`, `W/` =
`kelta-worker/src/main/java/io/kelta/worker/`. Terms of specs p1 and p2 are used as defined there;
[`README.md`](README.md)'s design calls 3, 4 and 8 apply. Slice 03 runs what this slice defines.

## 1. Scope

Inventory rows: `core.flows.definitions`, `core.flows.step-catalog`

Today 25 tenants hold 173 flows. A flow is a JSON state machine (Amazon States Language style)
with a type (record-triggered, scheduled, NATS-triggered, autolaunched, screen), a trigger
config, a run-as user, a step-logging level and a retention window. It is checked on save
(structure only: tools and parameters are not checked), and a publish endpoint snapshots it
into a version table that nothing reads (execution always uses the live definition; 0 publish
requests in 30 days). The tools a step can call are 16 handlers wired in Java and 13 hard-coded
designer forms; `GET /api/flows/resources` always answers an empty list.

This slice makes flows **data that is checked completely on save**:

- **`flows`**, a config type: a name, a trigger, an optional input schema, the definition, run-as,
  step logging, timeouts, retention. Every save is a version in the metadata history (spec p1/03
  contract item 5), with diff and revert; a run pins the version it started with (slice 03).
- **The flow definition language**, Kelta Next's own, specified by one JSON Schema in kn-protocol:
  eight state types, explicit transitions, Retry and Catch, `.$` keys for values read from the run
  state, RFC 9535 JSONPath.
- **`flow-tools`**, the catalog of what a task state can call: core tools, a system module's port
  tools, and tenant subflow tools. Each entry carries its parameter and result schemas, which the
  validator checks and the designer renders (slice 13).
- **`trigger-types`**, the catalog of what can start a flow, each with the schema of a flow's
  trigger config.

Entries join with their engines (README → Definition of done): this slice ships the two catalogs
empty of tools and with the `manual` trigger type only; slice 03 adds `flow.invoke` and tenant
subflow tools, slice 06 the record tools, 07 `record`, 09 `event`, 10 `notify.email`, 11
`approval.submit`, 14 `webhook`. Wait states are in the language but refused until slice 08.

Its cases are `acceptance/automation/tests/flow-definitions.spec.ts` (`forSlice('p3/02')`).

### Terms

| Term | Meaning |
|---|---|
| flow | A `flows` row. |
| definition | The flow's state machine: `startAt` and `states`. |
| state | One node of a definition, by name: `task`, `choice`, `pass`, `wait`, `parallel`, `map`, `succeed`, `fail`. |
| tool | A `flow-tools` entry; a `task` state names one by `key`. |
| trigger | The flow's `trigger`: a `trigger-types` key and its `config`. |
| run state | The JSON document a run carries from state to state (slice 03). |
| dynamic key | A parameter key ending in `.$`: its value is a JSONPath query on the run state, not a literal. |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A flow has a unique name per tenant, a description, an active flag (default inactive), a trigger, a definition, a run-as user, a step-logging level (full, errors only, none) and a retention window of 1–3650 days. | `AutomationSystemCollections.java:52-85` |
| R2 | A definition names its first state and a map of named states; each state has a type. | `RC/FlowDefinitionParser.java:46-96` |
| R3 | State types: task, choice, pass, wait, parallel, map, succeed, fail, and a subflow call (today `InvokeFlow`; here a task of a subflow tool, C9). | `FlowDefinitionParser.java:99-311` |
| R4 | A non-terminal state has exactly one of "next" and "end"; succeed and fail end the run; choice uses its rules and default. | `RC/FlowDefinitionValidator.java:69-189` |
| R5 | Every transition (next, a choice rule's next, default, a catch's next) names an existing state, and the first state exists. | `FlowDefinitionValidator.java` |
| R6 | Every problem is reported at once on save, each with where it is. | `W/listener/FlowDefinitionValidationHook.java` |
| R7 | Choice rules: `and`, `or`, `not`; string equality and order; glob match (`*`, `?`); numeric equality and order; boolean equality; is present; is null. | `RC/ChoiceRuleEvaluator.java:63-69` |
| R8 | Retry: the error names it matches (`States.ALL` matches any), an interval (default 1 s), a maximum and a backoff rate (default 2.0). Catch: the error names, where the error goes, the next state. | `RC/RetryPolicy.java`; `FlowDefinitionParser.java:99-119` |
| R9 | Input, parameters, result and output paths shape what a state reads and writes. | `RC/StateDataResolver.java` |
| R10 | Parallel runs branches; map runs an iterator over an array with a maximum concurrency. | `FlowDefinitionParser.java` |
| R11 | Retired step kinds (`DELAY`, `CREATE_TASK`) are refused on save. | `FlowDefinitionValidator.java:33-35` |
| R12 | Flows are tenant data; only an admin with `MANAGE_WORKFLOWS` writes them. | gateway route; `MANAGE_WORKFLOWS` |
| R13 | A flow's earlier definitions are kept and visible. | `flow_version`, `GET /api/flows/{id}/versions` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The language is Kelta Next's own**, one JSON Schema (`flow-definition.v1`), with camelCase members like every other config file (`startAt`, `states`, `type`, `next`, `end`, `tool`, `parameters`, `inputPath`, `resultPath`, `outputPath`, `retry`, `catch`, `timeoutSeconds`). State types are lower case. The Phase 7 converter maps today's PascalCase documents. | yes | rule 2: Kelta Next's own contract; config files are one style |
| C2 | **Dynamic values are `.$` keys**, not `${…}` templates inside strings: `{"recordId.$": "$.record.id"}`. A `.$` key may sit at any depth of a payload template, as in the States Language: `{"attributes": {"amount.$": "$.input.amount"}}`, `{"filter": {"amount": {"gte.$": "$.input.min"}}}` (D14). A literal string is never parsed. Today a template that is the whole string keeps the value's type, a partial one is concatenated, and a missing path becomes `""`; here a `.$` value is one RFC 9535 query (slice 03 says what a missing value does). String building is a later intrinsic, not string parsing. | yes | a value cannot be read as a path by accident; one JSONPath dialect (ROADMAP → core-flows) |
| C3 | **The whole flow is checked on save**, not only its graph: the JSON Schema, every transition (R5), no unreachable state, every task's tool exists in `flow-tools` and is usable from this flow's trigger type, every task's literal parameters and the presence of required ones (literal or `.$`) against the tool's `inputSchema`, at any depth (D14), a literal the `inputSchema` marks `x-kn-ref` being a reference of the flow like any config reference (spec p2/08: graph edge, `400 reference`, `409 IN_USE`), every `.$` value is a well-formed query, and the size limits (C12). **Amended by kn-dev spec p6/10 C8:** an `api-operation` row has no `timeoutSeconds` of its own; a task on it is checked against `apis.call.max-timeout-seconds`, and its default is the operation's, else the API's, else `apis.call.default-timeout-seconds`. Each problem in `definition` is one error object, `422` with its `FLOW_*` code (definition checks, as spec p2/29's `VIEW_INVALID`), its `source.pointer` the member at fault (`/data/attributes/definition/states/Check/next`). The other attributes are field checks, `400` at their pointer (spec p2/08): a `trigger.type` that names no `trigger-types` key is `400 reference`, and `trigger.config` answers the constraint's code under `/data/attributes/trigger/config/`. | yes | today a bad tool name or parameter fails at run time |
| C4 | **No separate publish.** Every save of a valid flow is the new version: the metadata history (spec p1/03 item 5) keeps each one with who and when, diff and one-click revert. A run pins the version it started with (slice 03), so editing a flow never changes a run in flight. `flow_version`, `POST /api/flows/{id}/publish` and the versions endpoints go. | yes | publish was never used (0 requests, never read by execution); one history mechanism for every config type |
| C5 | **Trying a change without touching production** is done the way every config change is: an inactive copy, a test run of an inactive flow (slice 03, `test: true`), or a development environment and a pull request (spec p2/37). | — | rule 10; no per-type draft mechanism |
| C6 | **The trigger is one object** `{type, config}` where `type` is a `trigger-types` key and `config` is checked against that type's `configSchema`. `flowType` and its five-value enum go. A flow's schedule is not a trigger: it is a `scheduled-jobs` row of the `flow.run` job type naming the flow (README design call 2, slice 03). `screen` flows are `later` (`core.flows.member-launchable`); `NATS_TRIGGERED` becomes `event` (slice 09). | yes | catalogs, not enums; one scheduler |
| C7 | **`active: true` needs a runnable flow**: a run-as user that is an active user of the tenant when the trigger type needs one (`trigger-types.requiresRunAs`), and no state type or tool that is not yet available. Activation is refused otherwise: a missing run-as user is `400` `required` and an inactive one `400` `runAsInactive`, at `/data/attributes/runAs`, and a `runAs` that names no user of the tenant `400 reference` (D13); any write that leaves `runAs` naming another user (a create, a `runAs` change, activation, any other edit) needs the writer's profile to give every system permission, collection action and field visibility the target's profile gives in the compiled bundle, else `400 runAsNotPermitted` at `/data/attributes/runAs` (spec p3/06 C17 (c), D15); an unavailable state type or tool is `422` `FLOW_NOT_RUNNABLE` at its pointer in `definition`. | yes | an active flow that cannot run is a silent failure |
| C8 | **Choice rules are structured** `{variable, operator, value}` (or `valuePath` to compare with another path) with `and`/`or`/`not`, the operators of R7 named `eq`, `ne`, `lt`, `le`, `gt`, `ge`, `matches`, `isPresent`, `isNull`, plus `in` (one of a list). A comparison with a missing variable is false (today `NumericLessThan` is true for a missing number). | yes | reference bug 8; one operator vocabulary |
| C9 | **A subflow is a task**: today's `InvokeFlow` state is a task of the core tool `flow.invoke` (slice 03) or of a tenant subflow tool (C11). One state type fewer; the subflow gets Retry, Catch and the timeout like any task. | yes | one mechanism |
| C10 | **`flow-tools` is a catalog** (ROADMAP → Catalogs): `key`, `displayName`, `description`, `category`, `kind` (`core`, `port`, `flow`; later `module`, `api-operation`, `script`), `inputSchema`, `outputSchema`, `errors` (the error names it raises, which Catch may name), `triggerTypes` (where it is usable; empty: everywhere), `timeoutSeconds` and `maxTimeoutSeconds`, `retry` (the default a task gets when it has none), `idempotent`, `configEditor` (a `components` key, default the generic `JsonSchemaForm`), `since`. Core and module entries come from packages; `GET /api/flows/resources` goes. **Amended by kn-dev spec p6/10 C3:** an `api-operation` row is derived from a tenant's `apis` item (`api.<api>.<operation>`), written only by core as `PlatformWriter::API_TOOLS`, in no tree; every other writer is refused. | yes | the designer and the validator read one catalog |
| C11 | **Tenant subflow tools** are tenant `flow-tools` rows of kind `flow`, naming a flow whose `inputSchema` and `outputSchema` become the tool's: a reusable step without code (ROADMAP → Product enhancements). Only `kind: flow` rows are tenant-writable, and a tenant-created key starts `tenant.` (`400 toolKeyReserved` otherwise, D7): package keys never do, so a tenant row can never shadow `record.create` or a future core or module key; the named flow must exist and have an input schema. Deleting a flow that a tool names is refused by the dependency graph (spec p2/08). | yes | ROADMAP P3 enhancement |
| C12 | **Limits are settings**: `flows.definition.max-states` (default 200), `flows.definition.max-bytes` (262144), `flows.definition.max-depth` (parallel and map nesting, default 5), `flows.definition.max-retry` (the largest `maxRetries`, default 10). | yes | rule 1 |
| C13 | **`inputSchema`** (optional JSON Schema, spec p1/04's subset) declares a flow's launch input; slice 03 checks a launch against it and the designer offers its fields. | yes | a launched flow says what it needs |
| C14 | **`trigger-types` is a catalog**: `key`, `displayName`, `description`, `configSchema`, `requiresRunAs`, `runState` (the JSON Schema of what the trigger puts in the run state: slice 03's `trigger`, `record`, `input`), `since`; spec p3/13 C10 adds `inputSchemaAllowed`. This slice ships `manual` (started by the launch API or a scheduled job; `requiresRunAs: false`, since the caller or the job's `runAs` acts); spec p3/12 C8 gives it an optional config `collection`, so a launch may name a record of it. | yes | data, not an enum |
| C15 | **Retry is `maxRetries`** (retries after the first attempt, 0 to the C12 limit, default 3), `intervalSeconds` (default 1), `backoffRate` (default 2.0), `maxIntervalSeconds` (optional cap). The first retrier whose `errorEquals` matches applies (today the largest `MaxAttempts` of all policies applies to every error). | yes | an unambiguous name; reference bug |
| C16 | **Catch's `resultPath` defaults to `$.error`**, and `resultPath: null` discards a state's result (today neither exists: `$` replaced the whole state, and there was no discard). | yes | the common case is the default |
| C17 | **Wait states are in the language** (`seconds`, `secondsPath`, `timestamp`, `timestampPath`, `signal`) but a flow that uses one is refused on save with `FLOW_STATE_TYPE_UNAVAILABLE` until slice 08 lands (spec p3/08 C1 lifts it: built 2026-11-09, so a wait saves; the case below expects either answer by the stack's slices). | yes | entries join with their engines |
| C18 | **Deleting a flow** whose runs are not final is slice 03's rule; a delete never removes run history (it goes with retention, slice 04). Today a delete cascades over every run. | yes | history outlives its flow |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `POST /api/flows/{id}/publish`, `GET …/versions`, `…/versions/{n}`, `flow_version` | C4 | 0 requests; never read by execution |
| `GET /api/flows/resources` | C10 (it always answered `[]`) | reference finding 9 |
| `flowType` `SCREEN` | `later` row `core.flows.member-launchable` | — |
| `FlowName`/`FlowId` resolved from templates at run time | a subflow tool's flow is a reference checked on save (C9, C11) | — |
| The `_metadata` member (designer layout) | the designer keeps canvas positions in the flow's optional `layout` attribute (beside `definition`, not inside it), which the engine never reads | slice 13 |
| `TRANSFORM_DATA` step in the designer | dropped row `core.flows.transform-data-step` | — |

## 5. Open questions

None for Craig. Design calls open to review:

- **D1.** No draft/publish split (C4, C5). If the designer later needs to save an unfinished flow,
  it keeps the draft in the browser or saves an inactive copy; the server never stores an invalid
  flow.
- **D2.** Unreachable states are refused (C3), not warned: a definition is a program, and a dead
  branch is almost always a wiring mistake in the designer.

Design calls made while building (2026-11-08):

- **D3. One code for the rest of the language.** A member `flow-definition.v1` refuses that no
  other `FLOW_*` code covers (a missing, unknown or misspelled member, a wrong type, a value
  outside its enum, `value` and `valuePath` together, a state name that is not pointer-safe) is
  `422 FLOW_DEFINITION_INVALID` at the member. kn-protocol's `flow-corpus.v1.json` holds the valid
  and invalid documents with their codes and pointers; kn-core's validator and ajv both run it.
- **D4. Field checks first.** One answer has one status, so when any field check fails (`400`),
  the definition is not checked; a write with a clean trigger, schemas and run-as gets every
  `422` problem of its definition at once.
- **D5. Schemas.** `inputSchema`, `outputSchema` (on `flows` and package `flow-tools`) and a
  trigger type's `configSchema` are spec p1/04's subset; a schema outside it is `400 format` at the
  attribute. `flows` gains an optional **`outputSchema`**: a subflow tool's output is its flow's
  (C11).
- **D6. Who reads and writes.** `flows` and `flow-tools` are read and written with
  `MANAGE_WORKFLOWS`. `trigger-types` is read-only and readable by every API caller, like
  `event-types` and `components`.
- **D7. Tenant tools.** A tenant (any API caller) writes, updates or deletes only `flow-tools` rows
  of kind `flow`; any other kind is `403 FORBIDDEN`, since packages own it. A tenant-created key
  starts `tenant.` (`400 toolKeyReserved`), a subflow tool sets no schemas of its own
  (`toolSchemaFromFlow`), and its flow must have an `inputSchema` (`flowInputSchemaMissing`; also on
  the `flows` write that would remove it). A missing flow is `400 reference` from the reference
  guards, which also refuse deleting a flow a tool names (`409 IN_USE`). Subflow tools are checked
  now; an active flow that uses one is `422 FLOW_NOT_RUNNABLE` until slice 03 runs them.
- **D8. Names.** A second flow with an existing name is `400 unique` at `/data/attributes/name`,
  like every config type's natural key (`unique: true`), not `409`: a field error answers `400`
  (2026-11-08 field-error rule). The same holds for a `flow-tools` key.
- **D13. `runAs` is an email.** It names the user by email (the `users` natural key), as spec
  p3/01's scheduled jobs do, so a flow file reads the same in every environment of a git-backed
  tenant. `users` is data, not a config type, so the reference guards do not resolve it: the flow
  rules check it on every save, `400 reference` at `/data/attributes/runAs` when no user of the
  tenant has that email, and the C7 activation checks after. There is no foreign key: a user is
  deactivated, not deleted, and an inactive run-as user is refused at activation (C7) and at run
  time (slice 03).
- **D14. Nested parameters and references** (asked by spec p3/06). A `.$` key may sit at any
  depth of `parameters`; an object literal holding one is checked member by member against its
  property's schema, and an array holding one waits for the run. A task's `parameters` carry
  `x-kn-schema-from: {ref: "tool", pointer: "/inputSchema"}` in `flow-definition.v1`, so the
  config walker reads literals through the named tool's schema: a literal it marks `x-kn-ref`
  (06's collection names) is an edge of the flow's graph, a missing target is the reference
  guard's `400 reference` at the literal's pointer, and its delete is `409 IN_USE` (kn-protocol
  #152). A subflow tool's row has no `inputSchema`, so its parameters give no edges.
- **D15. Acting as another user** (spec p3/06 C17 (c), Craig 2026-11-08). One hook,
  `core_authz::run_as::RunAsCovered`, bound on `flows` here and on `scheduled-jobs` by slice 01,
  compares the writer's and the target's profiles in the tenant's compiled bundle: the target's
  system permissions are a subset of the writer's; every collection action the target's profile
  allows (an object grant, or a permission that grants it, as the bundle compiles them) the
  writer's allows; and every field is at least as visible to the writer. Comparing raw object
  grants would refuse an administrator whose access comes from permissions. The writer itself
  and the same profile pass; a package write and a platform administrator are not compared. The
  flow checks read users' email, status and profile, so under spec p2/24's closure a profile
  that cannot read `users` writes no flow (`403`): a flow acts as users, so its author sees them,
  which fits C17 (a)'s admin-grade `MANAGE_WORKFLOWS`.
- **D9. Parameters.** A task without `parameters` passes its input whole, so the tool's required
  names are checked only when `parameters` is present; each required name may be a literal or a
  `.$` key. A literal is checked against the property's schema, a `.$` value only as a query.
- **D10. The JSONPath subset** is RFC 9535 without filter selectors and function extensions,
  checked against the compliance suite's cases of that subset (CTS commit `20ebdcce`); a filter is
  `FLOW_PATH_INVALID`. `resultPath`, `secondsPath`, `timestampPath`, a choice `variable` and
  `valuePath` must be singular queries (names and indexes only).
- **D11. Reachability** is checked only when `startAt` names a state: with an unknown start, every
  state would be reported unreachable, which hides the one real mistake.
- **D12. Contracts.** kn-protocol's catalog schemas reference other schemas by absolute `$id`, like
  every schema kn-core embeds, so the generated `flow-tools` and `trigger-types` type schemas are
  self-contained (kn-protocol #147). A retrier's `backoffRate` defaults to `2`, written as an
  integer: the embedded type schemas stay in the canonical pretty form kn-protocol's JavaScript
  check can read (kn-protocol #149).

## 6. Test map

### Black-box (`acceptance/automation/tests/flow-definitions.spec.ts`, `forSlice('p3/02')`)

| Rule | Test |
|---|---|
| R1, R2, C14 | `flow-definitions.spec.ts › a manual flow with pass and succeed states saves` |
| R4, R5, R6, C3 | `flow-definitions.spec.ts › every graph problem is reported at once at its pointer` |
| C3 | `flow-definitions.spec.ts › an unreachable state is refused` |
| C3, C10 | `flow-definitions.spec.ts › a task naming an unknown tool is refused` |
| C3 | `flow-definitions.spec.ts › a malformed dynamic value is refused` |
| C6, C14 | `flow-definitions.spec.ts › an unknown trigger type is refused` |
| C8 | `flow-definitions.spec.ts › choice rules use the structured operators` |
| R11, C1 | `flow-definitions.spec.ts › retired and unknown state types are refused` |
| C12 | `flow-definitions.spec.ts › a definition over max-states is refused` |
| C15 | `flow-definitions.spec.ts › maxRetries above the limit is refused` |
| C17 | `flow-definitions.spec.ts › a wait state saves once wait lands` (refused before p3/08, `201` after) |
| C4, R13 | `flow-definitions.spec.ts › each save is a version with a diff` |
| C10, C14 | `flow-definitions.spec.ts › the catalogs are readable and refuse tenant writes` |
| R12 | `flow-definitions.spec.ts › a member can neither read nor write flows` |
| R1 | `flow-definitions.spec.ts › flow names are unique per tenant` |
| R12 | `flow-definitions.spec.ts › another tenant's flows are invisible` |

### Internal

| Rule | Test | Where |
|---|---|---|
| C1 | `core_flows::definition::tests::definition_schema_vectors` (kn-protocol `flow-corpus.v1.json`'s valid and invalid documents, with their codes and pointers) | kn-core |
| C2 | `core_flows::paths::tests::rfc9535_compliance_subset` (the CTS cases the engine accepts), `filters_and_functions_are_refused` | kn-core |
| C3 | `core_flows::definition::tests::tool_parameters_checked_against_input_schema`, `dynamic_members_at_any_depth`; `core_metadata::graph::tests::literal_parameters_reference_what_the_tool_schema_names`; `kn_core::authz_it::flows::field_checks_answer_400_and_definition_checks_422`, `literal_parameters_are_references` | kn-core |
| C9, C11 | `kn_core::authz_it::flows::subflow_tool_names_an_existing_flow` (and `core_flows::definition::tests::subflow_tools_are_not_runnable_yet`) | kn-core |
| C11 | `core_metadata::graph::tests::flow_named_by_a_tool_cannot_be_deleted` | kn-core |
| C12 | `core_flows::definition::tests::depth_and_size_limits`; `kn_core::authz_it::flows::the_state_limit_is_a_setting` | kn-core |
| C7 | `core_authz::run_as::tests::a_writer_covers_a_target_only_with_every_grant`; `kn_core::authz_it::flows::running_as_another_user_needs_their_rights`, `run_as_is_an_access_attribute`; `kn_core::authz_it::flows::refused_without_run_as_when_the_trigger_needs_one` (black-box with slice 07's `record` trigger, the first that needs one) | kn-core |
| R1, R12, C4 | `kn_core::authz_it::flows::a_manual_flow_saves_and_each_save_is_a_version`, `flows_need_manage_workflows` | kn-core |
| C4 | the metadata-contract round trip for `flows` and `flow-tools` | `acceptance/metadata-contract/` (by rule) |

## 7. Contracts touched

kn-protocol (spec text until Craig approves):

- `schemas/flows/flow-definition.v1.schema.json`: the language (C1, C2, C8, C15–C17), with
  fixtures of valid and invalid documents.
- `schemas/config/types/flows.v1.schema.json`: `name` (natural key, `^[a-z][a-z0-9-]{0,62}$`),
  `displayName`, `description`, `active`, `trigger` (`type` `x-kn-ref` to `trigger-types`,
  `config`), `inputSchema`, `outputSchema` (D5), `definition` (`$ref` the language), `runAs` (a user's email, D13; `x-kn-access`, since a run acts with that
  user's permissions: a plan that changes it lists it in `access` and a PAT needs consent to apply
  it, spec p2/31 R21, R49, asked by spec p3/06 C16), `stepLogging` (`full` | `errors` | `none`, default `full`), `timeoutSeconds`,
  `retentionDays` (1–3650, optional), `layout` (optional, ignored by the engine).
- `schemas/catalogs/flow-tools.v1.schema.json` (C10, C11) and
  `schemas/catalogs/trigger-types.v1.schema.json` (C14).
- `errors.yaml` (`422` unless noted): `FLOW_START_UNKNOWN`, `FLOW_TARGET_UNKNOWN`,
  `FLOW_STATE_EXIT` (neither or both of `next` and `end`), `FLOW_STATE_UNREACHABLE`,
  `FLOW_STATE_TYPE_UNKNOWN`, `FLOW_STATE_TYPE_UNAVAILABLE`, `FLOW_TOOL_UNKNOWN`,
  `FLOW_TOOL_NOT_USABLE` (the tool's `triggerTypes`), `FLOW_PARAMETERS_INVALID`,
  `FLOW_PATH_INVALID`, `FLOW_LIMIT_EXCEEDED` (with `meta.limit` and `meta.setting`),
  `FLOW_NOT_RUNNABLE` (C7), `FLOW_DEFINITION_INVALID` (D3); constraints (`400`) `runAsInactive`
  (shared with spec p3/01), `toolKeyReserved`, `toolSchemaFromFlow`, `flowInputSchemaMissing` (D7);
  meta `limit` and `constraint`. The trigger's type and config are field checks (C3), with no flow
  code.
- Settings: C12's four keys (platform, tier and tenant scope).
- `openapi`: the generic config routes of `flows` and `flow-tools` (tenant `kind: flow` rows only),
  the read-only routes of `trigger-types`; history, diff and revert as every config type.

## 8. Docs to update

kn-core `CLAUDE.md` (the flows crate's definition module, `docs/flows.md` → Language);
`inventory/features.yaml` `core.flows.definitions` and `core.flows.step-catalog` (`planned: slice
p3/02`, green when built; the publish endpoints noted as cut); this status line.
