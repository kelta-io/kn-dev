# P3.06 — Record tools: `record.create`, `record.update`, `record.delete`, `record.query`, `record.aggregate`

> **Status:** ✅ Built (2026-11-09). Released in kn-core v0.45.0 (kn-core#195), the first release with the five tools and the admission debit; `kn` pins it at kn-dev [#464](https://github.com/kelta-io/kn-dev/pull/464). PRs: kn-core [#175](https://github.com/kelta-io/kn-core/pull/175) (the record entry, run identity, `WORKFLOW` source, `flowAccess`, C17 (a, b); v0.41.0), [#183](https://github.com/kelta-io/kn-core/pull/183) (the five tools on the engine), [#192](https://github.com/kelta-io/kn-core/pull/192) (D5's admission debit and C12's save-time checks); kn-sdk-rust [#68](https://github.com/kelta-io/kn-sdk-rust/pull/68) (kn-db savepoints and statement bounds); kn-protocol [#160](https://github.com/kelta-io/kn-protocol/pull/160) (the tool schemas, refusal `details`, `flowRun` on record events and versions), [#163](https://github.com/kelta-io/kn-protocol/pull/163) (`references`, never `relationships`, in tool schemas). The 17 cases of `acceptance/automation/tests/record-tools.spec.ts` passed with `KN_PHASE=3` on a local all-in-one test stack (`compose/overlays/p2.yaml`, `compose/overlays/p3.test.yaml`) of that pin, and again in a run of the whole suite with `KN_SLICES` naming p3/01 to p3/06, p3/08 and p3/09 (138 passed, none failed). Spec reviewed (Craig, 2026-11-09: "auto approve everything"); drafted 2026-11-08. Security slice: its code adds a run's identity to core-authz
> beside the HTTP assertion (CLAUDE.md rule 10, kn-core authz paths) and a change source to the
> record write pipeline. Reviewed by the reviewer bot on 2026-11-08 (kn-dev#426 comment
> 6727622510: 2 blockers, 8 major, 11 minor); every finding is accepted and answered in this
> revision (§9). Craig accepted Q1's recommendation on 2026-11-08 ("Accept Q1"): C17.
> **Repos:** kn-core (the five core tools, the run identity in core-authz, the record entry split
> at the transaction, the `WORKFLOW` change source, collections' `flowAccess`), kn-protocol (the
> tools' schemas, `flowAccess`, the record event's `flowRun`, the history resource's `flowRun`,
> the flow error's `details`, `x-kn-access` on `runAs`, as spec text until Craig approves), kn-dev
> (`acceptance/automation/`) · **Extractor session:** the Phase 3 planner session, 2026-11-08 ·
> **Implementer session:** the p3/06 implementer session, 2026-11-09
> **Reference:** `kelta-io/kelta` at `f0d4278` — trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths are relative to the `kelta-io/kelta` checkout. `MC/` =
`kelta-platform/runtime/runtime-module-core/src/main/java/io/kelta/runtime/module/core/handlers/`,
`RC/` = `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/`, `INT/` =
`kelta-platform/runtime/runtime-module-integration/src/main/java/io/kelta/runtime/module/integration/`.
kn-core paths are at `origin/main` `098d126` (v0.35.1). Terms of specs p3/01–03 (tool, task, run,
run state, step, actor, error name, dynamic key) and of the p2 specs (`TenantTx`, Cedar bundle,
field security, owner scope, `PlatformWriter`, system-maintained field, validation rule, record
event, admission) are used as defined there. [`README.md`](README.md)'s design calls 4, 5 and 6
apply; this spec corrects design call 6 (C5).

## 1. Scope

Inventory rows: `core.flows.record-actions`, `core.flows.sql-query` (re-decided `change`, Q3)

A flow's main job is record work: create a record from a launch's input, update the record that
triggered it, look records up, count and sum them. Today five handlers do it and a raw SQL step
does the rest. None of them checks authorization or field security: the run's actor is
attribution only (`RC/context/ActingUser.java:25-27`), so a flow writes and reads every record and
field of the tenant, and `SQL_QUERY` reads and writes any schema the application role reaches,
other tenants' included. Two of the five do nothing: `DELETE_RECORD` answers success and deletes
nothing, and `FIELD_UPDATE` never writes and always fails in a flow (§4).

This slice adds five core tools to `flow-tools` (spec p3/02 C10), each a thin client of the
entry the JSON:API record routes use, acting as the run's actor (spec p3/03 C14):

- **`record.create`**, **`record.update`**, **`record.delete`**: one record each, through the same
  gate and write pipeline as `POST`, `PATCH` and `DELETE /{slug}/api/{collection}[/{id}]`:
  Cedar, field security, owner scope, validation rules, quotas, history, the record event.
- **`record.query`** and **`record.aggregate`**: the query engine of spec p2/03 as the actor
  reads, with the API's filter grammar and aggregates. They replace `QUERY_RECORDS` and, by Q3,
  `SQL_QUERY`.

Flows write system-maintained fields as the actor, with the `WORKFLOW` change source, not as a
platform writer (C5). Record triggers (07) and the record timeline (12) build on this slice. Its
cases are `acceptance/automation/tests/record-tools.spec.ts` (`forSlice('p3/06')`).

### Terms

| Term | Meaning |
|---|---|
| record tool | One of the five `flow-tools` entries of this slice (`kind: core`). |
| actor | The user a run acts as (spec p3/03 C14): the caller, the run-as user, the original run's actor or the parent run's. |
| run identity | The opaque identity a record tool presents for the actor, made by one constructor in core-authz (C2): the counterpart of what `identify` makes from an HTTP request's verified assertion. |
| record entry | The shared function each record operation runs below HTTP, split at the transaction (C3). |
| resource object | A record as a tool answers it: `{type, id, attributes, references?, meta?}`, `type` being the collection's name, `references` each to-one reference's resource identifier (`{type, id}` or `null`). Not JSON:API's `relationships`: a tool's output lives in the run state, which is served as JSON:API attribute values (C1). |
| flow access | A collection's `flowAccess` (C12): `write`, `read` or `none`. |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A flow creates a record in a named collection from literal values and values of the run state, and the run state gets the created record and its id. | `MC/CreateRecordActionHandler.java:79-116`; `kn-acc:platform/tests/flows.spec.ts › a launched flow creates a record from its input` |
| R2 | A flow updates named fields of one record, named by id, leaving the others as they are, and the run state gets the updated record. | `MC/UpdateRecordActionHandler.java:88-126`; `kn-acc:platform/tests/flows.spec.ts › a record-triggered flow updates the record it fired on` |
| R3 | A flow's write runs the platform's write rules: field types and constraints, required fields, references, validation rules, defaults, auto-numbers, encryption, history, the record event. | `RC/query/DefaultQueryEngine.java:263-472` |
| R4 | A flow queries a collection with AND-ed field filters, a sort and a page size, and counts, sums, averages, minimums and maximums over the whole filtered set. Server-only fields are never returned. | `MC/QueryRecordsActionHandler.java:87-171`; `DefaultQueryEngine.java:190-246, 533-578` |
| R5 | A flow writes a system-maintained field that the API refuses (`400 systemMaintained` at its pointer); an API write that leaves the value as it is succeeds. | `kelta-test-harness/…/SystemMaintainedFieldScenarioTest.java:36-99`; `kn-acc:api/tests/harness/system-maintained-field.spec.ts` |
| R6 | A flow reaches only its own tenant's records. | tenant binding (`SQL_QUERY` breaks it: §4) |
| R7 | A flow's write is attributed to the run's actor (`createdBy`, `updatedBy`, the record event's user). | `MC/FlowAuditStamp.java:40-61`; kelta#2137 |
| R8 | A failed record step can be retried and caught. | `RC/flow/executor/TaskStateExecutor.java:158-215` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Five catalog entries** in `flow-tools` (`kind: core`, `category: records`, usable from every trigger type), each with an `inputSchema`, an `outputSchema` and its `errors` (C6). Inputs mirror the JSON:API request: `record.create` `{collection, attributes, references?}`; `record.update` `{collection, id, attributes?, references?}` (at least one of the two); `record.delete` `{collection, id}`; `record.query` `{collection, filter?, sort?, fields?, pageSize?, page?}`; `record.aggregate` `{collection, filter?, groupBy?, sumOf?, avgOf?, minOf?, maxOf?}`. `references` takes each to-one reference as the target's resource identifier (`{"owner": {"type": "users", "id": …}}`, `null` to clear it); the tool sends it as the API's linkage `data.relationships.owner.data`, which the route checks. The member is not `relationships`: a task's parameters are stored in `flows.definition`, its output in the run state and step logs, and the tools' schemas in `flow-tools`, all served as JSON:API attribute values, which never hold a `relationships` or `links` member (JSON:API 1.1 → Attributes; kn-jsonapi refuses such a resource). Values come from the run state by dynamic keys at any depth of `parameters` (`{"attributes": {"amount.$": "$.input.amount"}}`; spec p3/02 C2, D14); a resolved value is never scanned again for `.$` keys. Each entry: `timeoutSeconds` 30, `maxTimeoutSeconds` 60, default `retry` `[{errorEquals: ["Record.Busy"], maxRetries: 2}]`, `idempotent: true` (C7). The `record.` keys are core keys: a tenant subflow tool cannot take one (spec p3/02 C11, D7: a tenant key starts `tenant.`, e.g. `tenant.approve`, else `400 toolKeyReserved`). | yes | design call 4; one request shape for the API and flows; today's `fieldMappings`, `updates`, `sourceField`, `recordIdField` and `targetCollectionId` were four ways to say the same thing, and the designer wrote a key the handler never read (§4) |
| C2 | **A run identity, checked at each step.** The record entry takes an opaque identity with private fields, made either by `identify(head)` from a verified assertion (HTTP) or by one `RunIdentity` constructor in core-authz: the run's tenant and the actor's user id, `platform_admin = false`, no `amr`, no client, and no prepared slot or view ceilings of `begin_write`. A source scan pins that constructor's callers to the record tools' module, and pins every writer of the actor columns of `flow-runs`, which now carry the authority an assertion's `sub` carries. Before each record tool call the engine checks the actor: an `ACTIVE` user of the run's tenant whose current profile holds `API_ACCESS` (what the edge requires of a record route, kn-core `routes.json` `core.api`), in a routable tenant; otherwise the step fails `Record.ActorUnavailable`. A run never acts as a guest, a platform admin or `Actor::Platform`; a run whose actor is not a user fails the same way and never falls back to `runAs` (slice 07 decides whether a guest's write starts a run). With no session `amr`, every rule that asks counts the run as a PAT (spec p2/31 R32). A profile, grant or field-security change applies from the next step. Amended by spec [p5/01](../p5/01-delegated-tokens.md) C21: a run a delegated request starts records `actorVia` (the install's principal), and each step is decided as the run identity and against the install's delegation profile; a disabled or uninstalled install fails the next step with `403`. | yes | README design call 6; today a flow's actor is attribution only, so every flow reads and writes the whole tenant |
| C3 | **One record entry, split at the transaction.** Each record operation runs one shared entry below HTTP, in two parts. *Before the transaction:* the caller's identity (C2 or `identify`), the platform-admin grant read (HTTP only) and the authorization convergence check. *Inside a borrowed transaction* (HTTP: its own; a tool: a savepoint of the step's `TenantTx`): lock the caller's row, read the caller, resolve the collection, the read-only and flow-access checks (C12), access, field admissions, the authorization fence, perform, the definition check; it returns the result and its pending receipts and commits nothing. HTTP keeps what is HTTP: the body, its deadline, its wait for convergence and its stale-definition retry loop (spec p1/08 C21), the commit, the answer. A tool never waits or sleeps (spec p3/03 C4): authorization that has not converged is `Record.Busy` at once and the queue's `runAt` backs off; a stale definition gets one retry in a nested savepoint with a fresh definition read. The engine runs the first part before it opens the step's transaction, so a step holds one connection. The flow-access check runs before any preparation, and a tool never reaches `begin_write`'s security preparation or the metadata and export locks (no collection with flow access needs them). No stage is copied into the tools. | no | a second write path is how today's flows skip authorization (§1); a second connection per step starves the pool (core-authz `records.rs:425-445`) |
| C4 | **`record.delete` deletes**, through the pipeline: delete guards, cascades (`query.cascade.max-records`, the owner-scope cascade authority), history and the record event, as `DELETE` does. Output `{type, id, deleted: true}`. | yes | reference bug: `DELETE_RECORD` answers success and deletes nothing |
| C5 | **The `WORKFLOW` lift for system-maintained fields.** A tool's request carries the change source `WORKFLOW` (spec p2/30's existing value), a private `Request` member set only by one constructor that a source scan pins beside `Request::caller` (`core-authz/src/field_access/scans.rs`), so no other pipeline caller can set it. Stage 4 then accepts a value for a field that (a) belongs to a user collection (`systemCollection: false`), (b) has `systemMaintained: true` set by the tenant and is no computed kind (rollup, auto-number, formula), and (c) is named literally under the task's `attributes`, where the save-time check sees it (C12). A field reached through a dynamic object (`"attributes.$": "$.input"`) keeps the API's `400 systemMaintained` (`Record.Invalid`): the flow's author, not its launcher or a record's writer, picks which maintained fields a flow writes. The four audit fields stay dropped, as for every writer (`pipeline.rs:886`). Every other stage runs as for the actor: field security must let the actor write the field. There is no flow `PlatformWriter`: `Actor::Platform` skips authorization, rules and quotas (spec p2/24 contract §3, p2/26 C6), which is today's bug, and writers are compile-time constants, so none can be named per flow. README design call 6 and the p2/24 contract's writer table say so. | yes | the field means "only automation sets it" (kn-core `kernel.rs:519-523`), not "anyone with a flow writes it unchecked" |
| C6 | **Named errors.** A refusal raises the error name of its record answer: `Record.NotFound` (`404`: a missing collection or record, a record outside the actor's owner scope, another tenant's id), `Record.Forbidden` (`403` of any code, and a collection without the tool's flow access, C12), `Record.Invalid` (`400` field codes, `ROLLUP_OVERFLOW`), `Record.RuleFailed` (`VALIDATION_RULE_FAILED`, `VALIDATION_RULE_ERROR`), `Record.Conflict` (`STALE_WRITE`, `UNIQUE_VIOLATION`, `REFERENCED_RECORD`, `CASCADE_TOO_LARGE`, `CONFIRMATION_REQUIRED`, `IN_USE`, and `RECORD_LOCKED`, spec p3/11 C11), `Record.QuotaExceeded` (`QUOTA_EXCEEDED`), `Record.QueryInvalid` (`INVALID_QUERY`, `AGGREGATE_TOO_LARGE`), `Record.Busy` (`DATABASE_BUSY`, `AUDIT_LIMIT_EXCEEDED`, authorization not converged, an exhausted admission budget: D5), `Record.ActorUnavailable` (C2). A statement timeout is `States.Timeout` (C13). A defect is `States.TaskFailed`. The error's `cause` lists `<code> at <pointer>` (and a rule's name) and never a value; the error object gains `details`, the list of `{code, pointer, rule?}`, so a choice can branch on a code. | yes | spec p3/03 C6; today every failure is `ActionFailed` and its cause can echo submitted values |
| C7 | **A step's writes commit with the step or not at all.** A record tool runs in a savepoint of the step's transaction (spec p3/03 C4), which stays unreleased until the step's result checks pass (run-state size, output path). Before the step commits, the engine re-reads the run's status under its row lock; a run cancelled meanwhile (spec p3/03 C12) rolls the savepoint back. A step that fails for any reason (the tool's error, `States.Timeout`, `States.ResultTooLarge`, a cancel) rolls the savepoint back before the failure is recorded, so Retry and Catch never follow a half-done step and a retry never writes twice. A crash repeats at most the step, whose earlier attempt never committed. A step holds the caller's row share lock and the authorization fence's shared lock until it commits: at most its task timeout (≤ 60 s), so a profile or grant change waits at most that long. | yes | design call 5 |
| C8 | **The actor's view, and no opened values in the run state.** Outputs are resource objects as the actor reads them: fields hidden from the actor are absent, and naming one in `filter`, `sort`, `fields`, `groupBy` or a measure is `Record.Forbidden`, as on the API. A record tool's read never opens a value: it projects without field keys, so encrypted values (spec p2/21) are absent, and so is any formula or rollup whose dependency closure (spec p2/24 contract §5.1) reaches an encrypted field. `meta.protectedFields` names the fields so left out that the actor would be served on the API (spec p2/21 R3), never a server-only, secret or hidden one. A tool may write an encrypted field from a run-state value: that value is in the run state because the launch or an earlier step put it there. Step logs hold the state before and after a step, never a tool's resolved parameters (spec p3/03), so the value is in a step log only where the run state already held it; the tool's result never holds it. | yes | field security on every read path (spec p2/24); run state and step logs are stored as plain JSON and kept until retention (specs p3/03, p3/04), outside the key ring |
| C9 | **`record.query`** takes the API's grammar as JSON: `filter` `{"<field>": {"<op>": value}}` with the API's operators (`eq`, `neq`, `in`, `isnull`, `gt`, `gte`, `lt`, `lte`, `contains`, `starts`, `ends`, `icontains`, `istarts`, `iends`, `ieq`, `containsAny`, `containsAll`), AND-ed; `sort` `["-amount", "name"]` (`id` last, as the API); `fields` (sparse fieldset); `pageSize` (default `flows.record-query.page-size`, 200; at most `query.page-size.max-internal`, 1000, this setting's first reader: a larger one is served at that maximum, as on the API, spec p1/08 R10, and `page.size` names the size served); `page` (1-based). Output `{records, page: {number, size}, hasMore}`: the tool reads `pageSize + 1` rows for `hasMore` and runs no count. An unknown operator is refused, never read as `eq`. The run state's size limit (`flows.run.max-state-bytes`, spec p3/03 C9) bounds what a page may hold: `States.ResultTooLarge`. | yes | one grammar (spec p2/03); reference bugs: an unknown operator became `eq`, `isnull` threw |
| C10 | **`record.aggregate`** takes the API's aggregate parameters and answers the API's `record-aggregates` attributes: `{total, groupBy, groups: [{key, count, sum, avg, min, max}]}`, over the whole filtered set, within `query.aggregate.*`. Counting is an aggregate with no `groupBy` (its `total`); `record.query` has no total. | yes | one aggregate shape (spec p2/03) |
| C11 | **The write names its run.** History rows of a tool's write have `changeSource: WORKFLOW`, `changedBy` the actor, and a `flowRun` relationship; the record event's envelope has `userId` the actor and `correlationId` the root run's id, and its record-change payload the new optional member `flowRun` (the run that wrote; after `ownerScoped`, kept when the payload is omitted), which slice 07's chain guard reads. Search indexes the write from its event as any other. | yes | the record timeline (slice 12) shows "changed by flow run R as Alice"; chain depth (07) needs the cause |
| C12 | **Flow access is data, and literals are checked on save.** Collections gain `flowAccess` (`write`, `read`, `none`): `write` by default for a user collection, `none` for a system or package collection unless its package sets it; kn-core's package sets `users` to `read`; a tenant may lower its own collections'. The three write tools need `write`, the two read tools `read` or `write`; `Record.Forbidden` otherwise. In a record tool's `inputSchema`, `collection` is `x-kn-ref` to `collections` by name with `onDelete: restrict` (spec p2/08 G1; the walker reads a task's `parameters` against its tool's `inputSchema`, spec p3/02 D14): a literal that names no collection fails the flow's save with `400 reference` at its pointer, and deleting a collection a flow names is `409 IN_USE`. A literal collection without the tool's flow access, and literal names under `attributes`, `references`, `filter` (field or operator), `sort`, `fields`, `groupBy` and the measures that the collection lacks, are each `422 FLOW_PARAMETERS_INVALID` at their pointer. A collection's names are the record API's: `id`, the audit fields and every field of the collection as it resolves, so a companion (spec p2/05, a `CURRENCY` field's `<name>_currency_code`) is a name wherever the API takes it. A dynamic `collection.$` or name is checked when the step runs (`Record.Forbidden`, `Record.Invalid`, `Record.QueryInvalid`), and so are values, by the pipeline. | yes | rule 1: which collections automation may touch is data, not a name list; spec p3/02 C3: a flow fails on save, not at 3 a.m. |
| C13 | **Timeouts reach the database.** Before each statement inside the savepoint, the tool's transaction gets a statement timeout of the smaller of the task's remaining budget (default 30 s, at most 60 s) and `db.tenant-tx.statement-timeout-ms`, through kn-db (the SQL guard keeps session settings there). A statement timeout fails the step `States.Timeout`, which is not retried by default (C7 rolls it back). The engine never drops a tool's future in the middle of a statement; a lost connection falls to the job's lease retry (spec p3/03 C19). | yes | CLAUDE.md rule 8; today no statement had a timeout and `maxRows` cut the list after fetching it all |
| C14 | **`FIELD_UPDATE` is `record.update`** of the record the run names: `{"collection.$": "$.record.type", "id.$": "$.record.id", "attributes": {…}}` once slice 07 puts the triggering record at `$.record`. | yes | README → Cut or merged; `FIELD_UPDATE` never wrote |
| C15 | **`SQL_QUERY` is replaced** by `record.query` and `record.aggregate` (Q3). The Phase 7 converter maps each tenant's SQL steps and lists any it cannot map before that tenant moves. | yes | README → Decisions, Q3 |
| C16 | **`runAs` is access** (spec p2/31 R21, R49): `flows.runAs` and `scheduled-jobs.runAs` are `x-kn-access`, so a plan that changes one lists it in its `access` section and a PAT needs consent to apply it. This amends specs p3/01 and p3/02's schemas. | yes | a run acts with its actor's permissions (C2), so naming the actor grants them |
| C17 | **Acting as another user needs a superset of their rights** (Q1, Craig 2026-11-08). (a) `MANAGE_WORKFLOWS`'s catalog description says it is admin-grade: "Create and modify flows and scheduled jobs. Admin-grade: a flow acts as other users." (b) kn-core's package no longer grants it to the seeded Solution Manager profile; an installed tenant's profile follows spec p2/36's package upgrade rules. (c) A write to a `flows` or `scheduled-jobs` row whose resulting `runAs` names another user (creating it, changing `runAs`, activating it, or changing anything else on it), and a retry of a run whose actor is another user (spec p3/03 C13), needs the writer's profile grants to include the target's: every system permission, object grant and field grant the target's profile gives in the tenant's compiled Cedar bundle (spec p2/14) is also given by the writer's (one set comparison; the same profile always passes). Record-level access (ownership, sharing) is not compared. Otherwise a save answers `400 runAsNotPermitted` at `/data/attributes/runAs`, and a retry `403 RUN_AS_NOT_PERMITTED`. A PAT applying a plan is checked as its user. (a) and (b) land in this slice; (c) lands where `runAs` is written or a retry made, before this slice: specs p3/01 C16 (`scheduled-jobs`), p3/02 C7 (`flows`, activation) and p3/03 C13 (retry). | yes | a run acts with its actor's permissions (C2); Q1 |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `SQL_QUERY` (raw SQL, DML, DDL, schema-qualified names) | Q3; it bypasses every check and reaches other tenants' schemas | `INT/handlers/SqlQueryActionHandler.java:122-131`; `.claude/docs/concerns.md:369-380` |
| `FIELD_UPDATE` as its own handler | C14; it wrote nothing and failed with a `NullPointerException` in every flow | `MC/FieldUpdateActionHandler.java:79-83`; `docs/authoring/flows.md:244-262` |
| `DELETE_RECORD`'s success without a delete | C4 | `MC/DeleteRecordActionHandler.java:35-73` |
| Config keys `targetCollectionName`, `targetCollectionId`, `fieldMappings`, `updates`, `sourceField`, `recordIdField`, `filters[]`, `aggregations[]` and the output aliases `recordId`, `targetRecordId`, `recordData`, `updatedFields`, `totalCount` | C1, C9, C10; the converter maps them | `MC/*ActionHandler.java` |
| `UPDATE_RECORD`'s fallback that takes an unresolved `recordIdField` string as the id; the reversed id precedence of `DELETE_RECORD` | one `id` member | `UpdateRecordActionHandler.java:212-234`; `DeleteRecordActionHandler.java:108-121` |
| A blank target field skipped silently; an unknown filter operator read as `eq` | C9, C12 | `CreateRecordActionHandler.java:79-98`; `QueryRecordsActionHandler.java:156-171` |
| Writing `users`, config types, read-only and package collections from a flow | C12, D2 | no usage data; each has its own path |
| Bulk update or delete by filter | none today; a map over `record.query` does it, bounded by `flows.run.max-steps` (child steps count toward the root, spec p3/03 C9). A map that updates records out of its own filter re-queries page 1 until it is empty, since offset pages shift. | — |
| `include` in `record.query` | none today; a second query does it | `QueryRecordsActionHandler.java:87-93` |

## 5. Open questions

- **Q1. Who may author flows that act as other users?** *Decided (Craig, 2026-11-08: "Accept
  Q1"): all three parts of the recommendation, built as C17.* The question as asked: A run acts with its actor's permissions
  (C2), and whoever writes a flow decides what its runs do. A holder of `MANAGE_WORKFLOWS` can
  therefore act as other users: as a scheduled or event flow's `runAs` user; as whoever writes a
  record that starts a record-triggered flow (slice 07 acts as the writer); as the admin who
  launches a flow the holder last edited; as the original actor when another admin retries a run
  (spec p3/03 R11), with a subflow the holder edited since (a child run takes the current
  version, spec p3/03 C11). The seeded packages grant `MANAGE_WORKFLOWS` to System Administrator
  and to Solution Manager (kn-core `metadata/system/records/profile-system-permissions.json`), and
  Solution Manager holds neither `VIEW_ALL_DATA`, `MODIFY_ALL_DATA` nor `MANAGE_USERS`. A check on
  `runAs` alone cannot close the record-trigger, launch, retry and subflow paths. Today a
  reference flow skips authorization entirely (§1), so a Solution Manager reaches all data already.
  *Recommendation:* (a) `MANAGE_WORKFLOWS` is admin-grade: its catalog description and the
  profile editor say "acts as other users through flows"; (b) drop it from the seeded Solution
  Manager profile, so no seeded non-admin profile authors flows; (c) as defence in depth for
  custom profiles, a person may set `runAs` to another user, activate a flow or scheduled job that
  runs as one, or retry another user's run only when they hold every system permission that user
  holds (`400 runAsNotPermitted` at `/data/attributes/runAs`; `403` on a retry). Author-bounded runs
  (actor ∩ each flow version's author) become a slice when a tenant wants non-admin flow builders.
  The residual paths (a record-triggered run acting as the writer, an admin launching a flow
  another holder edited, a subflow edited under a run, and records the target owns or is shared
  that the writer's same profile does not reach) stay open to holders of a custom profile with
  `MANAGE_WORKFLOWS`, which (a) marks admin-grade.

Design calls open to review:

- **D1. Run identity stays inside the tenant.** It never carries platform-admin rights, a guest's
  or another tenant's (C2), so a flow's reach is at most its tenant's admin's.
- **D2. Record tools write user collections only**, and read them plus collections whose package
  opted in (`users`: read). `users` has its own invitation path, config types have plan/apply and
  git management (specs p2/31, p2/37), read-only collections are read-only to everyone, and
  run records such as `flow-runs` have actions of their own: writing one from a flow would start a
  root run outside the run tree's limits. A package opts a collection in by data when a flow
  needs it.
- **D3. No optimistic concurrency in `record.update`.** A flow that reads a record in one step and
  updates it in a later one may overwrite a change made in between: the last write wins, as an
  API `PATCH` without `If-Match` (and as today). An `ifMatch` member joins when a flow needs it.
- **D4. Opened values stay out (C8)** even for an actor who may read them. Copying an encrypted
  value between records without opening it can be a later `record.copy-protected` tool.
- **D5. Tool calls spend the tenant's admission.** Rate admission (spec p2/18) is per HTTP request
  at the edge, and one admitted write can start a record-triggered run of up to
  `flows.run.max-steps` tool calls (slice 07). When the tenant's budget is finite, each record
  tool call takes one unit from the tenant's admission key through kn-core's admission authority;
  an exhausted budget is `Record.Busy`, and the next attempt's `runAt` is the budget's retry time.
  Quotas apply too (pipeline stage 8b).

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
| R8, C6 | `record-tools.spec.ts › a refused write raises Record.Invalid that catch takes, without a value in its cause` |
| C7 | `record-tools.spec.ts › a write in a step that then fails leaves nothing` |
| R3, C6 | `record-tools.spec.ts › a validation rule raises Record.RuleFailed` |
| C6 | `record-tools.spec.ts › an unknown record id raises Record.NotFound` |
| C2, C17 | `record-tools.spec.ts › a run acting as a member is refused where the member is refused` |
| C17 | `record-tools.spec.ts › MANAGE_WORKFLOWS says it is admin-grade` |
| R5, C5 | `record-tools.spec.ts › a flow writes a system-maintained field the API cannot change` |
| C11 | `record-tools.spec.ts › a flow's write is history source WORKFLOW naming the run and the actor` |
| C8 | `record-tools.spec.ts › encrypted values stay out of the run state` |
| C9, C12, D2 | `record-tools.spec.ts › literal collections, fields and operators are checked on save` |
| R6 | `record-tools.spec.ts › another tenant's record is not found` |

### Internal

| Rule | Test | Where |
|---|---|---|
| C3 | `kn_core::authz_it::record_tools::route_and_tool_answer_alike` (one table of inputs: the route's status and code and the tool's error name agree for every stage) | kn-core |
| C3 | `kn_core::authz_it::http_write_holds_one_connection`, `kn_core::authz_it::record_tools::a_step_holds_one_connection` (a flow's create and query on a pool of one) | kn-core |
| C3 | `kn_core::authz_it::run_identity::unconverged_authorization_is_busy_without_sleeping`, `…::a_tool_call_writes_only_in_the_step_transaction` (the stale-definition retry is the route's own loop, run once in a nested savepoint: §10) | kn-core |
| C2 | `core_authz::run_identity::only_the_record_tools_build_it`, `…::actor_columns_are_written_only_by_the_engine` (source scans) | kn-core |
| C2 | `kn_core::authz_it::run_identity::cedar_principal_is_never_platform_admin` (`platformAdmin = false`, no `MANAGE_TENANTS`, no `amr` or credential, so every rule that asks counts the run as a PAT, a non-user actor refused, an unknown tenant without a run identity, no prepared slot, no view, no security preparation; on the real gate and database) | kn-core |
| C2 | `kn_core::authz_it::record_tools::actor_must_be_active_with_api_access` (retries of one run, each acting as its actor: without `API_ACCESS`, without the object grant, `INACTIVE`; each change applies from the next call) | kn-core |
| C5 | `core_authz::field_access::workflow_source_is_set_only_by_its_constructor` (source scan) | kn-core |
| C5 | `kn_core::record_tools::tests::literal_names_are_the_written_keys` (a dynamic collection lifts nothing), `core_metadata::pipeline::tests::workflow_lift_bounds` (user collections only; tenant-set, not computed: no formula, rollup or auto-number; literal names only; audit fields dropped; field security still applies) | kn-core |
| C6 | `kn_core::record_tools::tests::every_record_error_has_a_flow_name` (every code the record routes answer, by code then by status; a statement timeout, a defect) | kn-core |
| C6 | `kn_core::record_tools::tests::cause_never_holds_a_value`, `kn_core::authz_it::record_tools::write_rules_apply_to_tool_writes` (the error's `details`) | kn-core |
| C7 | `kn_core::authz_it::record_tools::a_failed_step_rolls_back_its_write` (result too large), `…::statements_wait_at_most_the_smaller_budget` (timeout); `kn_core::records_it::flow_runs::a_failed_step_tool_leaves_nothing` (a tool error, then Catch) | kn-core |
| C7 | `kn_core::records_it::flow_runs::cancel_during_a_record_step_discards_its_write`, `…::crash_after_a_record_write_writes_once`, `…::an_unreadable_step_after_a_tool_fails_the_run` (a step tool that writes, on the engine) | kn-core |
| C4 | `kn_core::authz_it::record_tools::delete_cascades_like_the_route` (a detail created by `record.create` with `references`, then gone with its master) | kn-core |
| C1 | `kn_core::record_tools::tests::an_update_changes_something`, `…::a_resource_has_no_links` (`references` in as linkage, out from linkage; no `relationships` or `links` in a tool's output); kn-protocol `scripts/flow-contract.test.mjs › no record tool schema names a JSON:API reserved member` | kn-core, kn-protocol |
| C8 | `kn_core::authz_it::record_tools::the_run_state_holds_only_what_the_actor_reads` (a hidden field absent and refused in a filter; an encrypted value absent and named in `meta.protectedFields`; an encrypted write's value reaches neither the tool's result nor that result in a step log); the keyless projection's formula closure and `protectedFields` naming are p2/21's (`kn_core::records_it::protection::an_unreadable_value_is_left_out_and_named_in_meta`, `…::an_unserved_or_sparse_excluded_field_is_not_named`) | kn-core |
| C9 | `kn_core::authz_it::record_tools::page_size_default_and_max_are_settings` (`hasMore` from one row past the page; a larger `pageSize` served at the maximum), `…::a_flow_writes_and_reads_as_its_actor` (no count); `kn_core::record_tools::tests::query_parameters_are_the_apis` | kn-core |
| C10 | `kn_core::authz_it::record_tools::a_flow_writes_and_reads_as_its_actor`, `kn_core::record_tools::tests::aggregate_parameters_are_the_apis` | kn-core |
| C11 | `core_outbox::tests::record_event_names_the_flow_run_and_root_correlation`, `core_metadata::history::tests::workflow_rows_name_the_run` | kn-core |
| C12 | `core_model::package::tests::flow_access_defaults` (user `write`, system and package `none`, `users` `read`), `kn_core::authz_it::run_identity::flow_access_is_data` (the tools' refusal, a tenant lowering its own, no `include`), `kn_core::record_tools::literals::tests::{flow_access_is_checked_on_save, literal_names_are_checked_on_save}`, `kn_core::authz_it::record_tools::{literals_are_checked_on_save, literals_past_the_state_cap_are_not_read}` (the flows route's `422`; past the state cap, no per-task read) | kn-core |
| C13 | `kn_core::authz_it::record_tools::statements_wait_at_most_the_smaller_budget` (the task's 1 s budget, then `db.tenant-tx.statement-timeout-ms` below the default 30 s) | kn-core |
| C16 | the metadata-contract case for `x-kn-access` on `runAs` | `acceptance/metadata-contract/` (by rule) |
| C17 (c) | the superset tests of specs p3/01 C16, p3/02 C7 and p3/03 C13 (create, change, activate, edit, PAT apply, retry; the same profile passes) | kn-core |
| C17 | `core_model::package::tests::solution_manager_has_no_manage_workflows`, `…::manage_workflows_description_says_admin_grade` | kn-core |
| D5 | `kn_core::authz_it::record_tools::finite_admission_budget_is_spent_per_call` (the next attempt waits for the retry time), `kn_core::admission::it::{a_tool_call_spends_one_unit_without_a_context, a_tool_call_needs_the_authority_only_on_a_finite_budget}` | kn-core |
| R3 | `kn_core::authz_it::record_tools::write_rules_apply_to_tool_writes` (a default, a required field; no record quota applies to a user collection, and the name map covers `QUOTA_EXCEEDED`) | kn-core |
| C14 | deferred to slice 07 (`$.record`) | — |
| C15 | deferred to Phase 7 (the converter) | — |

## 7. Contracts touched

kn-protocol (spec text until Craig approves):

- `schemas/flows/tools/record.create.v1.schema.json`, `record.update`, `record.delete`,
  `record.query`, `record.aggregate`: input and output schemas (C1, C4, C8–C10; `collection` as
  `x-kn-ref` with `onDelete: restrict`, C12); the five `flow-tools` core entries with their
  `errors` (C6), timeouts and default retry.
- `schemas/resources/flow-runs.v1.schema.json` and `flow-run-steps`: the error object gains
  optional `details` (`[{code, pointer, rule?}]`, C6).
- `schemas/config/types/collections`: `flowAccess` (`write` | `read` | `none`, C12).
- `schemas/config/types/flows.v1.schema.json` and `scheduled-jobs`: `runAs` gains `x-kn-access`
  (C16; amends specs p3/01 and p3/02).
- The record event (`record-changed.v1`, `KELTA_RECORDS`): optional payload member `flowRun` after
  `ownerScoped` (C11; kn-protocol#160).
- `schemas/resources/record-versions` (spec p2/30): `changeSource` `WORKFLOW` documented, optional
  relationship `flowRun` (C11).
- Settings: `flows.record-query.page-size` (default 200; platform, tier and tenant scope, at most
  `query.page-size.max-internal`).
- `errors.yaml`: constraint `runAsNotPermitted` (`400`) and code `RUN_AS_NOT_PERMITTED` (`403`, a
  retry), C17. Save-time parameter problems are `400 reference` and `FLOW_PARAMETERS_INVALID`.

## 8. Docs to update

kn-core `CLAUDE.md` and `docs/flows.md` (→ Record tools: the record entry's two parts, the run
identity, the `WORKFLOW` lift, the error names, flow access), `docs/authorization.md` (the run
identity beside the HTTP assertion), `docs/errors.md` (the encrypted-filter code is
`INVALID_QUERY`, as the code answers); kn-dev `CLAUDE.md` (rule 10's kn-core authz paths include
the run identity and the `WORKFLOW` constructor; kn-core's `.github/CODEOWNERS` lists
`core-metadata/src/pipeline.rs`, `kn-core/src/record_tools.rs` and `record_tools/`,
kn-core#196); spec p2/24's contract §3 writer table (done in
this spec's PR) and its §2 consumer table when the slice lands (the record tools as a read
consumer through `ReadScope`); `specs/p3/README.md` design call 6 (C5);
`inventory/features.yaml` `core.flows.record-actions` and `core.flows.sql-query` (`planned:
slice p3/06`, green when built); specs p3/01 C16, p3/02 C7 and p3/03 C13 (C17's check, when it
lands); kn-core `metadata/system/records/permissions.json` and `profile-system-permissions.json`
(C17); this status line.

## 9. Review

The reviewer bot's findings (kn-dev#426 comment 6727622510) and where each is answered:

| Finding | Answer |
|---|---|
| B1 the shared entry's convergence wait and C21 retry need a second connection and sleep inside the step | C3: the entry splits at the transaction; identity and convergence run before the step's transaction; a tool answers `Record.Busy` instead of waiting and retries a stale definition once in a nested savepoint; tests `::a_step_holds_one_connection`, `::http_write_holds_one_connection` |
| B2 formulas over encrypted fields leak plaintext into the run state | C8: tool reads never open a value; formulas and rollups over an encrypted closure are left out; test `::formula_over_encrypted_is_protected` |
| M1 the evidence constructor is the wrong pin; `Principal` fields are public | C2: an opaque identity, one `RunIdentity` constructor, scan-pinned with the writers of the run's actor columns; test `::cedar_principal_is_never_platform_admin` |
| M2 `API_ACCESS`, routable tenant and guest actors | C2: checked before each call, `Record.ActorUnavailable`; a guest never falls back to `runAs` |
| M3 the `WORKFLOW` lift is unbounded | C5: a private `Request` member set by one scan-pinned constructor; user collections, tenant-set non-computed fields, literal names only; audit fields dropped, as the code does |
| M4 `runAs` without PAT consent | C16: `x-kn-access` on both `runAs` attributes |
| M5 Q1 understates the reach | Q1 rewritten with every path and a three-part recommendation for Craig |
| M6 timeouts drop futures; `QUERY_TIMEOUT` retried as `Record.Busy` | C13: a statement timeout per statement through kn-db; every statement timeout is `States.Timeout`; C6 updated |
| M7 "writable collection" is too broad (`flow-runs`) | C12: `flowAccess` as data, user collections `write`, system and package `none`; D2 |
| M8 `x-kn-ref` answers `400 reference`; graph mechanism; nested `.$` | C12 matches spec p3/02 D14 (`400 reference`, `409 IN_USE`); C1 cites p3/02 C2 and D14 and says resolved values are not re-scanned |
| m1 `changedBy` is a relationship | the history case reads `relatedId(row, 'changedBy')` |
| m2 the rollback case cannot fail | new case `a write in a step that then fails leaves nothing` (`States.ResultTooLarge` after a successful create) |
| m3 `protectedFields` must not name server-only or hidden fields | C8 |
| m4 encrypted values written from the run state | C8: stated, and step-log snapshots mask them |
| m5 admission and the map bound | D5: tool calls spend the admission budget; §4 cites `flows.run.max-steps` |
| m6 locks held for the step | C7 states the bound; `maxTimeoutSeconds` lowered to 60 |
| m7 cancel race and released savepoints | C7 |
| m8 `count(*)` and offset paging under updates | C9 (`pageSize + 1`); §4 bulk note |
| m9 test-map gaps | operators and `users` in the save case; cascade, root correlation internal; C14, C15 marked deferred |
| m10 the p2/24 contract rows | §3 writer table amended in this PR; §2 consumer row when the slice lands (§8) |
| m11 `record.*` keys against tenant rows | C1: core keys; tenant subflow tool keys start `tenant.` (spec p3/02 C11, D7) |

## 10. Build notes

Design calls the implementer made where the spec left the shape open (CLAUDE.md → Operating
procedure 3):

- **Where the tools live.** `core-flow-runs` (spec p3/03) depends on neither core-api nor
  core-authz, so the five tools are kn-core's `record_tools` module: kn-core wires them into the
  engine's tool table beside its other tools, and calls `core_api::records::tool_ready` /
  `tool_call` with `RecordGate::run_identity`. The scan
  `core_authz::run_identity::only_the_record_tools_build_it` pins that module. Kn-dev spec p6/12
  C29 adds one caller inside it: `record_tools::run_identity_for_documents`, whose only caller is
  the documents tool `document.generate` (`record_tools/documents.rs`), so the scan's two paths
  stay as they are.
- **Who writes a run's actor** (C2): `core_authz::run_identity::actor_columns_are_written_only_by_the_engine`
  lets three `core-flow-runs` files build a `NewRun`: `engine.rs` (a child run, its parent's
  actor), `job.rs` (a scheduled `flow.run` job's run, the job's `runAs` user, spec p3/03 C14)
  and `events.rs` (an event's run, the flow's active `runAs` user, spec p3/09 C8). Any other
  file that builds one fails the scan.
- **The record entry's tool API** (C3) is `core_api::records::{tool_ready, tool_call}`. A tool's
  call builds the matching route's request head (method, `/{slug}/api/{collection}[/{id}]`, the
  query parameters, no headers), so every stage, error and answer is the route's own;
  `tool_call` runs each attempt in a nested savepoint of the step's `TenantTx` (kn-db v0.25.0
  `TenantTx::savepoint`) and returns the document and the pending events. `Gate::ready` is the
  zero-wait convergence check; `Gate::borrows` is false for the collections whose
  `begin_write` takes the security preparation, the export guard or a metadata lock.
- **Refusals.** A collection without the tool's flow access is `403 FLOW_ACCESS_DENIED` (`Flows
  may not <action> <collection>`), before the access stage: `Record.Forbidden`. A run whose actor
  is no `ACTIVE` user of the tenant, or whose profile lacks `API_ACCESS`, is `401`:
  `Record.ActorUnavailable`. The record entry refuses a run identity in `begin_write` and
  `admit_view`.
- **`flowAccess` is an access attribute** (`x-kn-access`, spec p2/31 R21): a plan that raises it
  lists it in its `access` section. The column is `collection.flow_access` (NULL reads
  `write`); `users` sets `read` in the kernel.
- **Reads open no field keys** (C8): `Origin::Tool` projects with `core_api::formulas::Projection::withholding`, never the key ring. Each encrypted value the read would serve, and each served formula over one, is left out and named in `meta.protectedFields`; a null value reads as `null`, since it holds no secret. A failed open on the API stays `meta.unavailableFields` (spec p2/21 R3).
- **`references`, not `relationships`** (C1). The spec's first shape copied the API's `relationships`; a run whose state held a tool's resource could then not be read (`GET /api/flow-runs/{id}` answered `500`: kn-jsonapi refuses `relationships` or `links` inside an attribute value), and neither could a flow whose definition held the parameter, or the `flow-tools` rows whose schemas named it. kn-protocol#163 changed the contract; a contract test refuses either name in any tool schema.
- **A step tool** is `core_flow_runs::StepTool`: `prepare` runs outside any transaction under the task's deadline (the run identity, `tool_ready`), then `Prepared::call` runs in a savepoint of the step's `TenantTx`, with every statement bounded by what is left of the budget (kn-db `TenantTx::bound_statements`). The engine then locks the run's tree and rechecks it; a cancel meanwhile, a failed result check, an error or a timeout rolls the savepoint back, and only a kept result releases it and commits the tool's pending events with the step.
- **`record.query` reads one row ahead** (C9): `core_query::Engine::list_ahead` selects `pageSize + 1` rows and runs no count.
- **`pageSize` above the maximum** is served at the maximum, as the API serves `page[size]` (spec p1/08 R10). A refusal would give flows a second page grammar.
- **The C13 test's harness** builds the service's pool with `core_settings::SettingsTimeouts`, as `kn_core::settings::connect` does in production, so `db.tenant-tx.statement-timeout-ms` reaches the step's transaction there too.
- **The admission debit** (D5) is `kn_core::admission::ledger::spend`: `admit`'s tenant path
  without the edge's context, sequence and receipt (they make an edge's replay answer once; a
  tool call is spent once per attempt, as a client's retried request is). In the tenant's own
  short `TenantTx`, before the step's transaction opens: the gate's guards, the policy read under
  them, the actor's bundle (`quota.api-calls-per-day`, and the user's share key when
  `edge.rate-limit.user-share` is set), the heads in hash order, one clock sample, the debit.
  The record tool asks the authority only when the tenant's settings view says the budget is
  finite, as the edge's view decides; an unlimited budget needs no authority or clock provider.
  An exhausted key is `Record.Busy` with `retry_after`, which the engine's Retry takes as its
  least delay; a zero budget and an authority that cannot answer (no authority, recovering, a
  clock that does not continue) are `Record.Busy` too, as the API's `429` and `503`.
- **Save-time literal checks** (C12) are kn-core's validator `record-tool-literals` on `flows`,
  after its definition rules: `core_flows::each_task` finds each record tool task, its literal
  `collection` is read from the `collections` row (its `flowAccess`) and its active `fields`
  rows (with `id` and the audit fields), and each literal name the collection lacks, and each
  filter operator `core_catalogs::filter::Operator::parse` does not know, is `422
  FLOW_PARAMETERS_INVALID` at `definition/…/parameters/…`. A key with a dynamic value
  (`"amount.$"`) still names its field literally; a dynamic member (`"attributes.$"`) is left
  to the step. Field names are exact: the list grammar has no dotted paths. Each named
  collection is read once, and a definition with more tasks than `flows.definition.max-states`
  is left to the definition rules, which refuse its size: a save the definition rules stopped
  early on a field error reads no collection per task.
- **The lift's computed kinds** (C5): a field with a `formula`, `rollup` or `autoNumber` spec is
  never lifted, whatever its type entry's flags (the `AUTO_NUMBER` entry sets neither
  `computed` nor `platformDerived`, and an overwritten number would collide with the counter's
  next one). Only a task whose `collection` is literal lifts: with `collection.$` the author
  named no field of the collection a launcher passes in, so its literal attribute names lift
  nothing there.
- **An unreadable step after a call** (C7): when the engine cannot read the step's context
  after a step tool returns (its flow version or state is gone), it rolls the savepoint back,
  locks the run's tree again and fails the run with `States.TaskFailed`; failing it inside the
  savepoint would roll the failure back with the write and leave the run running with no step
  job.
- **A tool's read includes nothing** (C9, C12): `tool_call` refuses an `include` parameter
  (`400 INVALID_QUERY`), since an include target is not the tool's collection and would skip its
  flow access. `record.query` has no `include` member, so only a future caller could send one.
- **History** (C11): `data_record_version.flow_run` and `record_version.flow_run` hold the run;
  the version resource's `flowRun` relationship (type `flow-runs`) shows it.
- **C17 (b)'s fixtures**: kn-core's tests that used the Solution Manager as a
  `MANAGE_WORKFLOWS` holder without `users` read build that profile instead
  (`Harness::blind_author`); kn-dev's `acceptance/authz/support/authz.ts` drops
  `MANAGE_WORKFLOWS` from its built-in Solution Manager.
