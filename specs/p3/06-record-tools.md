# P3.06 — Record tools: `record.create`, `record.update`, `record.delete`, `record.query`, `record.aggregate`

> **Status:** ⚪ Draft (2026-11-08). Security slice: its code adds a trusted way to build a run's
> authorization evidence in core-authz (CLAUDE.md rule 10, kn-core authz paths) and a change source
> to the record write pipeline, so the reviewer bot reviews this spec.
> **Repos:** kn-core (the five core tools, run evidence in core-authz, the shared write and read
> entry the record routes and the tools both call, the `WORKFLOW` change source, the save-time
> checks), kn-protocol (the tools' schemas, the record event's `flowRun`, the history resource's
> `flowRun`, the flow error's `details`, as spec text until Craig approves), kn-dev
> (`acceptance/automation/`) · **Extractor session:** the Phase 3 planner session, 2026-11-08 ·
> **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `f0d4278` — trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths are relative to the `kelta-io/kelta` checkout. `MC/` =
`kelta-platform/runtime/runtime-module-core/src/main/java/io/kelta/runtime/module/core/handlers/`,
`RC/` = `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/`, `INT/` =
`kelta-platform/runtime/runtime-module-integration/src/main/java/io/kelta/runtime/module/integration/`,
`W/` = `kelta-worker/src/main/java/io/kelta/worker/`. Terms of specs p3/01–03 (tool, task, run,
run state, step, actor, error name, dynamic key) and of the p2 specs (`TenantTx`, Cedar bundle,
field security, owner scope, `PlatformWriter`, system-maintained field, validation rule, record
event) are used as defined there. [`README.md`](README.md)'s design calls 4, 5 and 6 apply; this
spec corrects design call 6 (C5).

## 1. Scope

Inventory rows: `core.flows.record-actions`, `core.flows.sql-query` (re-decided `change`, Q3)

A flow's main job is record work: create a record from a launch's input, update the record that
triggered it, look records up, count and sum them. Today five handlers do it (16 tools in all) and
a raw SQL step does the rest. None of them checks authorization or field security: the run's
actor is attribution only (`RC/context/ActingUser.java:25-27`), so a flow writes and reads every
record and field of the tenant, and `SQL_QUERY` reads and writes any schema the application role
reaches, other tenants' included. Two of the five do nothing: `DELETE_RECORD` answers success and
deletes nothing, and `FIELD_UPDATE` never writes and always fails in a flow (§4).

This slice adds five core tools to `flow-tools` (spec p3/02 C10), each a thin client of the
pipelines the JSON:API record routes use, acting as the run's actor (spec p3/03 C14):

- **`record.create`**, **`record.update`**, **`record.delete`**: one record each, through the same
  gate and write pipeline as `POST`, `PATCH` and `DELETE /{slug}/api/{collection}[/{id}]`:
  Cedar, field security, owner scope, validation rules, quotas, history, the record event.
- **`record.query`** and **`record.aggregate`**: the query engine of spec p2/03 as the actor
  reads, with the API's filter grammar and aggregates. They replace `QUERY_RECORDS` and, by Q3,
  `SQL_QUERY`.

Flows write system-maintained fields (spec p2/24) as the actor, with the `WORKFLOW` change
source, not as a platform writer (C5). Record triggers (07) and the record timeline (12) build on
this slice. Its cases are `acceptance/automation/tests/record-tools.spec.ts` (`forSlice('p3/06')`).

### Terms

| Term | Meaning |
|---|---|
| record tool | One of the five `flow-tools` entries of this slice (`kind: core`). |
| actor | The user a run acts as (spec p3/03 C14): the caller, the run-as user, the original run's actor or the parent run's. |
| run evidence | The authorization evidence a record tool presents for the actor: the gate's input that an HTTP request's verified assertion gives a route. |
| resource object | A record as JSON:API serves it: `{type, id, attributes, relationships?, meta?}`, `type` being the collection's name. |
| writable collection | A data collection (`kind: data`) that is not `readOnly` and is not `users` (C12). |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A flow creates a record in a named collection from literal values and values of the run state, and the run state gets the created record and its id. | `MC/CreateRecordActionHandler.java:79-116`; `kn-acc:platform/tests/flows.spec.ts › a launched flow creates a record from its input` |
| R2 | A flow updates named fields of one record, named by id, leaving the others as they are, and the run state gets the updated record. | `MC/UpdateRecordActionHandler.java:88-126`; `kn-acc:platform/tests/flows.spec.ts › a record-triggered flow updates the record it fired on` |
| R3 | A flow's write runs the platform's write rules: field types and constraints, required fields, references, validation rules, defaults, auto-numbers, encryption, history, the record event. | `RC/query/DefaultQueryEngine.java:263-472` |
| R4 | A flow queries a collection with AND-ed field filters, a sort and a page size, and counts, sums, averages, minimums and maximums over the whole filtered set. Server-only fields are never returned; formula and rollup values are. | `MC/QueryRecordsActionHandler.java:87-171`; `DefaultQueryEngine.java:190-246, 533-578` |
| R5 | A flow writes a system-maintained field that the API refuses (`400 systemMaintained` at its pointer); an API write that leaves the value as it is succeeds. | `kelta-test-harness/…/SystemMaintainedFieldScenarioTest.java:36-99`; `kn-acc:api/tests/harness/system-maintained-field.spec.ts` |
| R6 | A flow reaches only its own tenant's records. | tenant binding (`SQL_QUERY` breaks it: §4) |
| R7 | A flow's write is attributed to the run's actor (`createdBy`, `updatedBy`, the record event's user). | `MC/FlowAuditStamp.java:40-61`; kelta#2137 |
| R8 | A failed record step can be retried and caught. | `RC/flow/executor/TaskStateExecutor.java:158-215` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Five catalog entries** in `flow-tools` (`kind: core`, `category: records`, usable from every trigger type), each with an `inputSchema`, an `outputSchema` and its `errors` (C6). Inputs mirror the JSON:API request: `record.create` `{collection, attributes, relationships?}`; `record.update` `{collection, id, attributes?, relationships?}` (at least one of the two); `record.delete` `{collection, id}`; `record.query` `{collection, filter?, sort?, fields?, pageSize?, page?}`; `record.aggregate` `{collection, filter?, groupBy?, sumOf?, avgOf?, minOf?, maxOf?}`. `relationships` takes the API's shape (`{"owner": {"data": {"type": "users", "id": …}}}`). Values come from the run state by dynamic keys at any depth of `parameters` (`{"attributes": {"amount.$": "$.input.amount"}}`, spec p3/02 C2). Each entry: `timeoutSeconds` 30, `maxTimeoutSeconds` 120, default `retry` `[{errorEquals: ["Record.Busy"], maxRetries: 2}]`, `idempotent: true` (C7). | yes | design call 4; one request shape for the API and flows; today's `fieldMappings`, `updates`, `sourceField`, `recordIdField` and `targetCollectionId` were four ways to say the same thing, and the designer wrote a key the handler never read (§4) |
| C2 | **A tool acts as the run's actor, with fresh evidence at each step.** Before each record tool call the engine reads the actor (spec p2/14's principal read): a missing or not `ACTIVE` user fails the step `Record.ActorInactive`. It then builds run evidence from that principal and the tenant's current Cedar bundle through one trusted constructor in core-authz, the only way besides an HTTP request's verified assertion to make the gate's evidence; a source scan pins its callers to the record tools' module, as `Request::caller`'s callers are pinned (`core-authz/src/field_access/scans.rs`). Run evidence is always `Actor::User` of the run's tenant: never `PlatformAdmin`, never a guest, never `Actor::Platform`, whatever grants the user holds elsewhere. It carries no session `amr`, so every rule that asks counts it as a PAT (spec p2/31 R32). A profile, grant or field-security change applies from the next step. | yes | README design call 6; today a flow's actor is attribution only, so every flow reads and writes the whole tenant |
| C3 | **One pipeline, two callers.** The record routes and the record tools call one shared entry for each operation, below the HTTP layer: the gate's steps (lock the caller's row, resolve the collection, the read-only check, access, field admissions, the authorization fence) and then the query engine and metadata pipeline, in the route's order. The route keeps only what is HTTP: parsing the body, the request deadline, mapping the answer. The stale-definition retry (spec p1/08 C21) and the wait for authorization to converge run inside the shared entry, bounded by the task's timeout. No stage is copied into the tools. | no | a second write path is how today's flows skip authorization (§1) |
| C4 | **`record.delete` deletes**, through the pipeline: delete guards, cascades (`query.cascade.max-records`, owner-scope cascade authority), history and the record event, as `DELETE` does. Output `{type, id, deleted: true}`. | yes | reference bug: `DELETE_RECORD` answers success and deletes nothing |
| C5 | **System-maintained fields are written as the actor, with the `WORKFLOW` change source.** A tool's write carries change source `WORKFLOW` (spec p2/30's existing value). Stage 4 of the pipeline then accepts a supplied value for a field whose `systemMaintained` is `true` on a tenant field that no platform stage computes; the four audit fields, rollups, auto-numbers, formulas and every kernel field stay refused (`400 systemMaintained`). Every other stage runs as for the actor: field security must let the actor write the field. There is no flow `PlatformWriter`: `Actor::Platform` skips authorization, rules and quotas (spec p2/24, p2/26 C6), which is today's bug, and a writer per flow cannot exist (writers are compile-time constants). README design call 6 is corrected to say so. | yes | the field means "only automation sets it" (kn-core `kernel.rs` field description), not "anyone with a flow writes it unchecked" |
| C6 | **Named errors.** A refusal raises the error name of its HTTP answer: `Record.NotFound` (`404`: a missing collection or record, a record outside the actor's owner scope, another tenant's id), `Record.Forbidden` (`403` of any code, and a collection that is not writable, C12), `Record.Invalid` (`400` field codes, `ROLLUP_OVERFLOW`), `Record.RuleFailed` (`VALIDATION_RULE_FAILED`, `VALIDATION_RULE_ERROR`), `Record.Conflict` (`STALE_WRITE`, `UNIQUE_VIOLATION`, `REFERENCED_RECORD`, `CASCADE_TOO_LARGE`, `CONFIRMATION_REQUIRED`, `IN_USE`), `Record.QuotaExceeded` (`QUOTA_EXCEEDED`), `Record.QueryInvalid` (`INVALID_QUERY`, `AGGREGATE_TOO_LARGE`), `Record.Busy` (`DATABASE_BUSY`, `QUERY_TIMEOUT`, `AUDIT_LIMIT_EXCEEDED`), `Record.ActorInactive` (C2). A defect is `States.TaskFailed`. The error's `cause` lists `<code> at <pointer>` (and a rule's name) and never a value; the error object gains `details`, the list of `{code, pointer, rule?}`, so a choice can branch on a code. | yes | spec p3/03 C6; today every failure is `ActionFailed` and its cause can echo submitted values |
| C7 | **A step's writes commit with the step or not at all.** A record tool runs in a savepoint of the step's transaction (spec p3/03 C4). If the step then fails for any reason (the tool's error, `States.Timeout`, `States.ResultTooLarge`, a cancel), the savepoint is rolled back before the failure is recorded, so Retry and Catch never follow a half-done step and a retry never writes twice. A crash repeats at most the step, whose earlier attempt never committed. | yes | design call 5 |
| C8 | **The actor's view, and no protected values in the run state.** Outputs are resource objects as the actor reads them: fields hidden from the actor are absent, and naming one in `filter`, `sort`, `fields`, `groupBy` or a measure is `Record.Forbidden`, as on the API. Formula and rollup values are included. Encrypted (spec p2/21) and server-only or secret values are never put in the run state: a record tool leaves them out of its output and lists their names in the resource object's `meta.protectedFields`. A tool may still write an encrypted field from a run-state value. | yes | field security on every read path (spec p2/24); run state and step logs are stored as plain JSON and kept until retention (spec p3/03, p3/04), so an opened value would sit outside the key ring |
| C9 | **`record.query`** takes the API's grammar as JSON: `filter` `{"<field>": {"<op>": value}}` with the API's operators (`eq`, `neq`, `in`, `isnull`, `gt`, `gte`, `lt`, `lte`, `contains`, `starts`, `ends`, `icontains`, `istarts`, `iends`, `ieq`, `containsAny`, `containsAll`), AND-ed; `sort` `["-amount", "name"]`; `fields` (sparse fieldset); `pageSize` (default `flows.record-query.page-size`, 200; at most `query.page-size.max-internal`, 1000, this setting's first reader); `page` (1-based). Output `{records, page: {number, size}, hasMore}`. An unknown operator is refused, never read as `eq`. The run state's size limit (`flows.run.max-state-bytes`, spec p3/03 C9) bounds what a page may hold: `States.ResultTooLarge`. | yes | one grammar (spec p2/03); reference bugs: an unknown operator became `eq`, `isnull` threw |
| C10 | **`record.aggregate`** takes the API's aggregate parameters and answers the API's `record-aggregates` attributes: `{total, groupBy, groups: [{key, count, sum, avg, min, max}]}`, over the whole filtered set, within `query.aggregate.*`. Counting is an aggregate with no `groupBy` (its `total`); `record.query` has no total. | yes | one aggregate shape (spec p2/03) |
| C11 | **The write names its run.** History rows of a tool's write have `changeSource: WORKFLOW`, `changedBy` the actor, and a `flowRun` relationship; the record event's envelope has `userId` the actor, `correlationId` the root run's id, and the new optional member `flowRun` (the run that wrote), which slice 07's chain guard reads. Search indexes the write from its event as any other. | yes | the record timeline (slice 12) shows "changed by flow run R as Alice"; chain depth (07) needs the cause |
| C12 | **Checked on save.** `collection` in a record tool's `inputSchema` is an `x-kn-ref` to `collections` (spec p2/08), so a literal value that names no collection fails the flow's save (`422 FLOW_PARAMETERS_INVALID` at its pointer) and the dependency graph records the edge. For the three write tools a literal collection must be writable, and the literal names under `attributes`, `relationships`, `filter`, `sort`, `fields`, `groupBy` and the measures must be fields of the collection: each problem is `FLOW_PARAMETERS_INVALID` at its pointer. A dynamic `collection.$` or name is checked when the step runs (`Record.Forbidden`, `Record.Invalid`, `Record.QueryInvalid`). Values are checked when the step runs, by the pipeline. | yes | spec p3/02 C3: a flow fails on save, not at 3 a.m. |
| C13 | **Timeouts reach the database.** A record tool's task timeout (default 30 s, at most 120 s) also bounds its statements: a statement still running when the budget ends is cancelled, and the step fails `States.Timeout` (C7 rolls it back). | yes | CLAUDE.md rule 8; today no statement had a timeout and `maxRows` cut the list after fetching it all |
| C14 | **`FIELD_UPDATE` is `record.update`** of the record the run names: `{"collection.$": "$.record.type", "id.$": "$.record.id", "attributes": {…}}` once slice 07 puts the triggering record at `$.record`. | yes | README → Cut or merged; `FIELD_UPDATE` never wrote |
| C15 | **`SQL_QUERY` is replaced** by `record.query` and `record.aggregate` (Q3). The Phase 7 converter maps each tenant's SQL steps and lists any it cannot map before that tenant moves. | yes | README → Decisions, Q3 |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `SQL_QUERY` (raw SQL, DML, DDL, schema-qualified names) | Q3; it bypasses every check and reaches other tenants' schemas | `INT/handlers/SqlQueryActionHandler.java:122-131`; `.claude/docs/concerns.md:369-380` |
| `FIELD_UPDATE` as its own handler | C14; it wrote nothing and failed with a `NullPointerException` in every flow | `MC/FieldUpdateActionHandler.java:79-83`; `docs/authoring/flows.md:244-262` |
| `DELETE_RECORD`'s success without a delete | C4 | `MC/DeleteRecordActionHandler.java:35-73` |
| Config keys `targetCollectionName`, `targetCollectionId`, `fieldMappings`, `updates`, `sourceField`, `recordIdField`, `filters[]`, `aggregations[]` and the output aliases `recordId`, `targetRecordId`, `recordData`, `updatedFields`, `totalCount` | C1, C9, C10; the converter maps them | `MC/*ActionHandler.java` |
| `UPDATE_RECORD`'s fallback that takes an unresolved `recordIdField` string as the id; the reversed id precedence of `DELETE_RECORD` | one `id` member | `UpdateRecordActionHandler.java:212-234`; `DeleteRecordActionHandler.java:108-121` |
| A blank target field skipped silently; an unknown filter operator read as `eq` | C9, C12 | `CreateRecordActionHandler.java:79-98`; `QueryRecordsActionHandler.java:156-171` |
| Writing `users`, config types and read-only collections from a flow | C12, D2 | no usage data; each has its own path |
| Bulk update or delete by filter | none today; a map over `record.query` does it, bounded by `flows.map.max-items` | — |
| `include` in `record.query` | none today; a second query does it | `QueryRecordsActionHandler.java:87-93` |

## 5. Open questions

- **Q1. Is `MANAGE_WORKFLOWS` admin-grade?** A run acts with its actor's permissions (C2), and
  whoever writes a flow decides what its runs do. So a holder of `MANAGE_WORKFLOWS` can act as
  other users: as a scheduled or event flow's `runAs` user, and as whoever writes a record that
  starts a record-triggered flow (slice 07, which acts as the writer). The seeded packages grant
  the permission to System Administrator and to Solution Manager
  (`metadata/system/records/profile-system-permissions.json`); Solution Manager holds neither
  `VIEW_ALL_DATA`, `MODIFY_ALL_DATA` nor `MANAGE_USERS`, so through a flow it reaches what an admin
  reaches. Today it reaches more: a reference flow skips authorization entirely (§1). Bounding a
  run by its author's rights too (actor ∩ the user who saved each flow version on the call path)
  closes this, but it costs a second authorization pass per write and stops a flow when its author
  leaves. *Recommendation:* keep the seeds and today's reach, and say it: the permission's
  catalog description and the profile editor mark `MANAGE_WORKFLOWS` admin-grade ("acts as other
  users through flows"). Author-bounded runs become a slice when a tenant wants flow builders
  without that power.

Design calls open to review (the reviewer bot):

- **D1. Run evidence stays inside the tenant.** It never carries platform-admin rights, a guest's
  or another tenant's (C2), so a flow's reach is at most its tenant's admin's.
- **D2. Record tools write data collections only.** `users` has its own invitation path, config
  types have plan/apply and git management (spec p2/31, p2/37), and read-only collections are
  read-only to everyone. A flow that must create users or change configuration gets a dedicated
  tool when a tenant needs one. Reads reach every collection the actor may read through the API.
- **D3. No optimistic concurrency in `record.update`.** A flow that reads a record in one step and
  updates it in a later one may overwrite a change made in between: the last write wins, as an
  API `PATCH` without `If-Match` (and as today). An `ifMatch` member joins when a flow needs it.
- **D4. Protected values stay out (C8)** even for an actor who may read them. Copying an encrypted
  value between records without opening it can be a later `record.copy-protected` tool.
- **D5. Rate admission does not apply to tool writes** (it is per HTTP request at the edge, spec
  p2/18); quotas do (stage 8b). A run's writes are bounded by `flows.run.max-steps` and
  `flows.map.max-items` instead.

## 6. Test map

### Black-box (`acceptance/automation/tests/record-tools.spec.ts`, `forSlice('p3/06')`)

| Rule | Test |
|---|---|
| C1 | `record-tools.spec.ts › the catalog lists the five record tools with their errors` |
| R1, R7, C1, C2 | `record-tools.spec.ts › a launched flow creates a record from its input as its caller` |
| R2 | `record-tools.spec.ts › a flow updates the named fields of a record` |
| C4 | `record-tools.spec.ts › a flow deletes a record` |
| R4, C9 | `record-tools.spec.ts › record.query filters, sorts and pages like the API` |
| C10 | `record-tools.spec.ts › record.aggregate counts and sums by group` |
| R8, C6, C7 | `record-tools.spec.ts › a refused write raises Record.Invalid, catch takes it, and nothing is written` |
| R3, C6 | `record-tools.spec.ts › a validation rule raises Record.RuleFailed` |
| C6 | `record-tools.spec.ts › an unknown record id raises Record.NotFound` |
| C2 | `record-tools.spec.ts › a run acting as a member is refused where the member is refused` |
| R5, C5 | `record-tools.spec.ts › a flow writes a system-maintained field the API cannot change` |
| C11 | `record-tools.spec.ts › a flow's write is history source WORKFLOW naming the run and the actor` |
| C8 | `record-tools.spec.ts › encrypted values stay out of the run state` |
| C12 | `record-tools.spec.ts › literal collections and field names are checked on save` |
| R6 | `record-tools.spec.ts › another tenant's record is not found` |

### Internal

| Rule | Test | Where |
|---|---|---|
| C3 | `core_flows::tools::record::route_and_tool_answer_alike` (one table of inputs: the route's status and code and the tool's error name agree for every stage) | kn-core |
| C2 | `core_authz::run_evidence::only_the_record_tools_build_it` (source scan) | kn-core |
| C2 | `core_authz::run_evidence::an_inactive_actor_fails_the_next_step`, `…::a_grant_change_applies_from_the_next_step` | kn-core |
| C2 | `core_authz::run_evidence::never_platform_admin_or_platform` | kn-core |
| C2 | `core_flows::tools::record::run_evidence_counts_as_a_pat` | kn-core |
| C5 | `core_metadata::pipeline::workflow_sets_tenant_maintained_fields_only` (audit fields, rollup, auto-number, formula and kernel fields refused; field security still applies) | kn-core |
| C6 | `core_flows::tools::record::every_api_error_has_a_flow_name` (exhaustive over `WriteError`, `EngineError`, `QueryError`) | kn-core |
| C6 | `core_flows::tools::record::cause_never_holds_a_value` | kn-core |
| C7 | `core_flows::tools::record::a_failed_step_rolls_back_its_write` (tool error, timeout, result too large after a successful write) | kn-core |
| C7 | `core_flows::engine::crash_after_a_record_write_writes_once` | kn-core |
| C8 | `core_flows::tools::record::hidden_fields_absent_and_refused_in_filters` | kn-core |
| C9 | `core_flows::tools::record::page_size_default_and_max_are_settings` | kn-core |
| C11 | `core_outbox::record_event_names_the_flow_run`, `core_metadata::history::workflow_rows_name_the_run` | kn-core |
| C13 | `core_flows::tools::record::timeout_cancels_the_statement` | kn-core |
| R3 | `core_flows::tools::record::quota_applies_to_tool_writes` | kn-core |

## 7. Contracts touched

kn-protocol (spec text until Craig approves):

- `schemas/flows/tools/record.create.v1.schema.json`, `record.update`, `record.delete`,
  `record.query`, `record.aggregate`: input and output schemas (C1, C4, C8–C10); the five
  `flow-tools` core entries with their `errors` (C6), timeouts and default retry.
- `schemas/resources/flow-runs.v1.schema.json` and `flow-run-steps`: the error object gains
  optional `details` (`[{code, pointer, rule?}]`, C6).
- The record event (`asyncapi`, `KELTA_RECORDS`): optional envelope member `flowRun` (C11).
- `schemas/resources/record-versions` (spec p2/30): `changeSource` `WORKFLOW` documented, optional
  relationship `flowRun` (C11).
- Settings: `flows.record-query.page-size` (default 200; platform, tier and tenant scope, at most
  `query.page-size.max-internal`).
- No new HTTP error code: save-time problems are `FLOW_PARAMETERS_INVALID` (spec p3/02).

## 8. Docs to update

kn-core `CLAUDE.md` and `docs/flows.md` (→ Record tools: the shared entry, run evidence, the
`WORKFLOW` source, the error names), `docs/authorization.md` (run evidence beside the HTTP
assertion), `docs/errors.md` (the encrypted-filter code is `INVALID_QUERY`, as the code answers);
kn-dev `CLAUDE.md` (rule 10's kn-core authz paths include run evidence); `specs/p3/README.md`
design call 6 (C5); `inventory/features.yaml` `core.flows.record-actions` and
`core.flows.sql-query` (`planned: slice p3/06`, green when built); this status line.
