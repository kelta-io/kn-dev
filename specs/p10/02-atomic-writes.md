# P10.02 — Atomic multi-record writes: `POST /api/operations`, all-or-nothing, with an idempotency key

> **Status:** 🟡 Built (2026-12-15; acceptance specs written, not yet run on a stack). Decisions of §5 as recommended; the deviations are listed under *Built* at the end. Not a security slice by itself: it adds no permission, reads no
> secret and relaxes no check, because every operation runs the whole record entry as the caller.
> It does add a route and a table that hold request bodies, and it touches the record write path,
> so the implementation PR is checked against `.github/security-paths.yaml` (it names `core-query`
> and `core-metadata/src/store.rs`); if it changes a listed path it waits for Craig's review
> (CLAUDE.md rule 10). The reviewer bot reviews the spec.
> **Repos:** kn-protocol, kn-core (`core-api`, `core-metadata`, `core-outbox`, `core-flows`,
> `core-jobs`), kn-sdk-rust (`kn-jsonapi` extension negotiation, `kn-module` helper), kn-sdk-web
> (a request builder), kn-dev (acceptance, inventory) · **Extractor session:** the session that adds
> this file · **Implementer session:** a different session (CLAUDE.md → Spec workflow).
> **Reference:** none for the feature. Today's Kelta has no multi-record write route (its agent tool
> `bulk_apply` called `/api/operations`, which was never a transaction: spec p5/14 → Not ported).
> This spec reads Kelta Next at `origin/main` `2112f4cbd`: the write pipeline and its stages
> (`kn-core/crates/core-metadata/src/pipeline.rs`), the record entry's four non-HTTP callers
> (`kn-core/crates/core-api/src/records.rs`: `tool_call`, `bulk_call`, `composed_call`,
> `composed_update`), the request's one instant (`core-metadata/src/extensions.rs` `WriteSession`),
> the composed command of spec p9/12 R13, bulk jobs (spec p6/09), and the extension plan of spec
> p2/40 D9.

"Spec pN/NN" names another slice and its terms are used as defined there: p2/40 (JSON:API
conformance; D9 reserves this route), p2/26 (validation rules), p2/30 (record history), p2/47 (seal
rules), p3/03 (flow runs), p3/06 (record tools), p6/09 (bulk jobs), p6/12 (documents' idempotency
key), p9/03 (tree scope). Slice 01 (lifecycles) is spec p10/01 and slice 04 (ledger) is spec
p10/04, which uses the group checks of R22.

## 1. Scope

Inventory rows: `core.query.atomic-operations` (today `later`; this slice turns it green), new
`core.api.idempotency-key`, `core.flows.record-transaction`.

**The jobs.** Some changes are one fact in the tenant's eyes and several records in the store: a
ledger entry and its counter-entry, a contract signed that creates an employment, its assignments
and a first task, an order with its lines, a run's results with their cost records. If the second
write fails after the first committed, the data is wrong, and a client retrying after a lost answer
may write it twice. Today every write route and every flow tool writes one record per transaction;
module code has no database access; the only multi-record transactions are a cascade and a hook's
effect (spec p2/27 → Pitfalls), and the one composed command is the node provisioning of p9/12.
Compensating flows and client-side retry loops are what tenants build instead, and they are not
safe for money.

**What this slice makes work.** Three parts.

1. **The route.** `POST /api/operations`, JSON:API 1.1's Atomic Operations extension: up to
   `atomic.max-operations` operations (`add`, `update`, `remove`) on records of any collections the
   caller may write, in one transaction, through the **whole** record entry for each one, with
   local ids (`lid`) so a later operation refers to a record an earlier one creates.
2. **Pre-validation and errors.** Every operation is checked and reported before the transaction
   is given up, so the caller sees every failure at once, each at its own pointer, and `dryRun` runs
   the request and rolls it back.
3. **Idempotency.** An `Idempotency-Key` makes a retry after a lost answer return the first answer,
   exactly once, with the key row committed in the same transaction as the writes.

The same engine serves a flow (`record.transaction`, R25) and a module (the install's principal
calls the route, R27). Bulk jobs stay best-effort per row (R28).

**Gate suites moved:** none. Black-box cases in `acceptance/api/tests/atomic-operations.spec.ts`
and `acceptance/automation/tests/record-transaction.spec.ts`, every case `forSlice('p10/02')`.

## 2. Behavior

There is nothing to keep from the reference. The rules are new.

### The route and the document

| # | Rule |
|---|---|
| R1 | **`POST /{slug}/api/operations`** takes `Content-Type: application/vnd.api+json; ext="https://jsonapi.org/ext/atomic"` and answers with the same `ext`. The extension is admitted on this route only (spec p2/40 D9): any other route with it is `415`, and this route without it is `415 UNSUPPORTED_MEDIA_TYPE` (`Content-Type must carry ext="https://jsonapi.org/ext/atomic"`); an `Accept` that does not allow it is `406 NOT_ACCEPTABLE`. A client's `profile` parameter is ignored. The route is one explicit route of kn-core's router with a route-table snapshot entry and an `x-kn-tree` tag of the record writes (CLAUDE.md rules 7; spec p9/04), and its own enforced deadline (R20). |
| R2 | **The body** is `{"atomic:operations": [ … ]}`: a non-empty array of at most `atomic.max-operations` (seeded 100, a setting with the `at-most-inherited` check as `bulk.max-rows`, spec p6/09 C13; `413 PAYLOAD_TOO_LARGE` with `meta.limit` past the body cap `atomic.max-body-bytes`, seeded 1 MiB; `400` at `/atomic:operations` for an empty or over-long array). No other top-level member but `meta` (ignored) is admitted (`400 INVALID_PAYLOAD`). |
| R3 | **An operation** is `{op, ref?, href?, data?, meta?}`. `op` is `add`, `update` or `remove` (`400` at `/atomic:operations/<i>/op` for another value). `add` takes `data` (a resource object with `type`, optional `lid`, `attributes`, `relationships`) and no `ref`; `update` takes `data` with `type` and `id` or `lid`, or the same in `ref`; `remove` takes `ref` with `type` and `id` or `lid`. A resource's `type` is a collection's name. An operation that addresses a relationship (`ref.relationship`) or a `href` is `400 unsupportedOperation` at its pointer in this slice (§4; resource bodies set relationships). A `meta` on an operation is ignored. |
| R4 | **Local ids.** `lid` is a client string (1–64 characters, `^[A-Za-z0-9._-]+$`) that names a record an `add` creates **earlier in the same request**: a later operation's `ref.lid`, a `data.lid` or a relationship linkage `{"type", "lid"}` resolves to the id the server made. A `lid` is unique in the request (`400 lidDuplicate` at the second one's pointer), is used for the **type** it was declared with (`409 TYPE_CONFLICT` otherwise), and may not be used before its `add` (`400 lidUnresolved` at the use's pointer; operations are in order and a forward reference is never reordered). A client-supplied `id` on an `add` is `403 CLIENT_ID_UNSUPPORTED` (spec p2/40 D10): ids stay server-generated, so a lid is the only handle. |
| R5 | **Sequential semantics.** Operations run in array order inside one transaction, and each sees the writes of the ones before it: an `update` after an `add`, a `remove` after an `update`, a unique-constraint check against a record added a line earlier (spec p2/05). The engine never reorders, merges or de-duplicates operations. Two operations on one record write two versions (spec p2/30 R2), as two requests would. |
| R6 | **The answer.** On success `200` with `{"atomic:results": [ … ]}`, one entry per operation in order: `{"data": <resource object>}` for an `add` and an `update` (the stored record as `GET` serves it to the caller, `ETag` in `data.meta.etag`), `{}` for a `remove`. `meta` holds `operations` (the count), `requestId` and, on a replay, `replayed: true` (R17). No `Location` header and no `links`. Resource objects are built by the one resource builder as single-record answers are, field security applied. |

### Authority and the write pipeline

| # | Rule |
|---|---|
| R7 | **Each operation is the single write, as the caller.** It runs `POST`, `PATCH` or `DELETE /{collection}[/{id}]`'s own steps (`entry_call`, as `composed_call` and `composed_update` do for p9/12): `API_ACCESS`, the gate, owner scope, tree scope and placement, field admissions, the write pipeline's every stage (read-only and system-maintained fields, defaults, derived values, validation, validation rules, seal rules, lifecycles, quotas, node quotas, history, search, events), and the record's own refusals (`RECORD_LOCKED`, `RECORD_SEALED`, `412` for a stale `If-Match`, `TRANSITION_MANAGED`). Nothing is skipped because the write is part of a group, and nothing is added to a caller's rights by composition. The operation's `meta.ifMatch` (a string) is the precondition of an `update` or `remove`. |
| R8 | **One request, one instant, one actor.** All operations share one `WriteSession` (the request's single instant, spec p4/11 C18), so every stamp (`createdAt`, `updatedAt`, effective stamps) in one request is the same instant, and its `correlationId` is the request id. The change source is `API`; every history version names the caller. A delegated token (spec p5/01) is checked per operation with its install's grants and an `x-kn-agent` `plan` tier operation is refused as a single write is (`OPERATION_NEEDS_APPROVAL`, spec p8/06 R8, `meta.operation` `atomic-operations`). |
| R9 | **A collection that does not admit a write refuses it per operation**: a system collection with no write route and a collection the caller cannot write are `403 FORBIDDEN`, an unknown collection `404 NOT_FOUND`, at the operation's pointer; a **module-owned** collection (`writableBy: module`, spec p4/12 C32) takes only that module's install principal. A record the caller cannot see is `404` for an `update` or `remove`, as the single route answers. |
| R10 | **Savepoint per operation.** Each operation runs in a nested savepoint of the request's transaction, as a record tool or bulk row does (`tool_call`, `bulk_call`); a stale definition gets the entry's one retry in its own savepoint (spec p1/08 C21). A failed operation's savepoint is rolled back so the next operation can still be checked (R12), and the request as a whole still commits nothing. |
| R11 | **Module hooks and effects run per operation.** Before-save, validator and effect hooks of bound modules (spec p4/11) run once per operation, each seeing the earlier operations' writes; the request's module-call budget (`WriteSession.calls`) is shared across the operations (to confirm the setting that bounds it; the budget must be per request, not per operation). A hook that calls out is under its own enforced timeout, and the request's deadline (R20) caps the total. |

### Pre-validation and per-record errors

| # | Rule |
|---|---|
| R12 | **Report every failure, then roll back.** The engine runs every operation in order (R10). If operation *i* fails, its savepoint is rolled back and its errors are collected; the engine continues with the next operation **unless** the failed operation `add`ed a `lid` that a later operation uses (that later operation is not run and adds no error of its own: it would only repeat the cause, and `meta.skipped` lists their indices). After the last operation, if any failed, the **whole** transaction rolls back, nothing is written, no event is enqueued and the answer carries every error. If none failed, the group checks run (R22) and then the transaction commits. The pass is bounded: the engine stops collecting at `atomic.max-errors` errors (seeded 50) and sets `meta.errorsTruncated: true`. |
| R13 | **Errors have pointers into the request.** Each error object is the single write's own error with its `source.pointer` prefixed by `/atomic:operations/<i>`: a field error at `/atomic:operations/<i>/data/attributes/<field>`, a relationship at `/atomic:operations/<i>/data/relationships/<field>`, a `ref` fault at `/atomic:operations/<i>/ref/id`, a refusal that names no field (`RECORD_SEALED`, `RECORD_LOCKED`, `409 UNIQUE_VIOLATION`, a stale `If-Match`) at `/atomic:operations/<i>`. `meta.operation` repeats `i` and `meta.lid` names the operation's lid when it has one, so a client maps an error back without parsing a pointer. Codes, titles and `meta` are exactly the single write's, which is why a client has one error handler. |
| R14 | **The response status is the first failing operation's**, and each error object carries its own `status`. A request whose body is invalid before any operation runs (`415`, `406`, `413`, an empty array, a missing `op`) is that status with no write attempted. |
| R15 | **`dryRun`.** `POST /api/operations?dryRun=true` (a name with a character outside `a-z`, spec p2/40 G3) runs R10–R12 and R22 as a real request would, then rolls the transaction back whatever the result: `200` with `atomic:results` as the writes would have answered (with the ids a real request would **not** get: ids in a dry run are generated and discarded, `meta.dryRun: true`), or the errors of R13. A dry run writes no record, version, search document, event, audit row or key row, takes no idempotency key (R16: `Idempotency-Key` with `dryRun` is `400`), and counts against the rate budget as a real request does. Module hooks bound to the collection **do** run (R11): WASM hooks can distinguish previews with the write-context import (§5 Q4). |

### Idempotency

| # | Rule |
|---|---|
| R16 | **`Idempotency-Key`** (a header, 1–128 characters of `[A-Za-z0-9._:-]`) makes the request retry-safe. The key is scoped to the tenant and the **calling principal** (the user, or the service or delegated principal and its install); another principal presenting the same key is a different key. A key on a request without writes is accepted and ignored. A malformed key is `400` at the header (`source.header`: `Idempotency-Key`). |
| R17 | **Exactly once.** In the request's transaction, **first**, the engine inserts a `idempotency_key` row (`tenant`, principal, key, `requestDigest`, `createdAt`); a unique index decides the race. A concurrent request with the same key blocks on that insert until the first commits or rolls back; after a commit it sees the row. The row is completed, in the same transaction and before commit, with the answer's status and body. A request whose transaction **commits** therefore leaves exactly one row with its answer; a request that **fails or rolls back** leaves none, and a retry runs again. A repeat of a committed request with the same key and the same `requestDigest` answers the stored status and body with `meta.replayed: true` and `meta.requestId` of the **first** request, runs no operation, enqueues no event and costs one point read. |
| R18 | **The digest** is the SHA-256 of the canonical (JCS, RFC 8785) request body, the `ext` and the route. The same key with a different digest is `409 IDEMPOTENCY_KEY_REUSED` (the existing code, spec p6/12 C16) with `source.header` `Idempotency-Key` and no write. The stored answer holds the same fields the caller was allowed to read when the request ran, nothing more; it is served only to the principal that made it (R16). |
| R19 | **Retention of keys.** A row older than `atomic.idempotency-ttl-hours` (seeded 24, at most 168) is deleted by the retention job type `core.atomic.idempotency.retention` (spec p3/04's catalog: bounded batches, uncounted, no event); a key reused after the window is a new request. The stored body is capped at `atomic.max-stored-response-bytes` (seeded 262 144): a larger answer is stored as its status and the record ids only, `meta.replayed` then serves `{"data": {"type", "id"}}` per result and `meta.replayedCompact: true`, so a retry never fails for size. A tenant's erasure or hold (spec p10/08) reaches the table like any record store. |

### Limits, time and failure

| # | Rule |
|---|---|
| R20 | **Every limit and deadline is a setting and is enforced** (rule 8): `atomic.max-operations` (R2), `atomic.max-body-bytes`, `atomic.max-written-rows` (seeded 1000: the sum of records written by operations **including cascade deletes and clears** and derived writes; past it `422 ATOMIC_TOO_LARGE`, `meta.limit`, nothing written; the single-write cascade cap of `with_cascade_max` still applies per operation and is `CASCADE_TOO_LARGE`), `atomic.deadline-ms` (the request's deadline, seeded 20 000 and never above `service.shutdown.deadline-ms` less 2000; `504 REQUEST_TIMEOUT` and nothing stored past it, the transaction rolled back by dropping it), and a per-statement timeout from the transaction's own settings. |
| R21 | **Contention is a retryable error, not a hang.** A deadlock, a lock timeout or a serialization failure anywhere in the group is `503 DATABASE_BUSY` with `Retry-After` and nothing written (spec p2/27, the single write's behavior); the engine does not retry by itself. A client that sent an `Idempotency-Key` retries safely. Row locks are taken in operation order; the engine does not reorder to avoid deadlocks, and the documentation tells a client with several updates to send them in a stable order (collection, then id). |
| R22 | **Group checks.** After the last operation and before commit, the engine runs every registered `GroupCheck` once, in a fixed order, in the request's transaction, handing it the list of `(collection, id, operation)` the request touched and its `TenantTx`. A check that refuses fails the whole request with its own error at `/atomic:operations` (or at an operation's pointer when it names one). The set is data-free **mechanism**: the trait lives in `core-metadata` beside `Pipeline::check_security_commit` (`pipeline.rs`, an existing commit-time check taking the transaction; to confirm it is the right pattern to follow), and checks are registered explicitly in `main()` (rule 6). This slice registers **none**: spec p10/04's ledger registers its balanced-group check; a module may not register one. A single-record write runs the same registered checks with one entry, so a check is not skipped on the single route. |
| R23 | **Events and the outbox.** Every operation's events (the record event, the config change for a config collection, audit rows, search work) are enqueued through the transactional outbox **in the request's transaction**: they commit with the writes and vanish with a rollback. The relay publishes them after the commit in outbox order; the request's `PendingReceipt`s are echoed to local subscribers after the commit (spec p1/05 C17) as for a single write. A failed or dry-run request enqueues nothing. The request does not add a combined "group committed" event: the events of one request share a `correlationId` (the request id, R8), which is how a consumer groups them, and spec p3/07 C7's chain-depth guard treats them as one chain. |
| R24 | **Config collections.** A request may write config collections (metadata, settings, flows) if the caller's rights allow; a `ConfigChanged` event is enqueued per config write and the registries change only in the handler (CLAUDE.md rule 3). A request that mixes a collection definition change (DDL, spec p1/07 Q4) with data writes is `422 ATOMIC_DDL_MIXED` and writes nothing: DDL takes the DDL session and cannot join the data transaction. A request of only config rows that are not DDL is allowed. |

### Flows, modules and bulk jobs

| # | Rule |
|---|---|
| R25 | **`record.transaction` is a core flow tool** (`kind: core`, `category: records`, usable from every trigger type). Input `{operations: [{op, collection, id?, lid?, attributes?, references?}]}`, with the field shapes of `record.create` and `record.update` (spec p3/06 C1, so no JSON:API envelope in a flow state), at most `atomic.max-operations` (checked on save for a literal list, `400` at the pointer; at run time `Record.Invalid`). Output `{results: [<tool resource>]}` in order. It runs R5–R14, R22–R24 in **the step's own transaction** (a savepoint tree under the step's `TenantTx`, spec p3/06 C3): the step's other effects, the run state and the next job commit with it (spec p3/03 C4), so a retried step writes once without a key. A failing operation fails the step with the single tool's error name for the first failure (`Record.Invalid`, `Record.Conflict`, `Record.Forbidden`, spec p3/06 C6) and `details` holding every error as R13 shapes them (pointers into the tool's `operations`). Flow access (`flowAccess`, spec p3/06 C12) is checked per operation's collection. A flow never takes an idempotency key: the step's atomicity is the guarantee. |
| R26 | **Run limits apply.** A `record.transaction` call counts as one step against `flows.run.max-steps` (spec p3/03 C9) and its operations count against `atomic.max-written-rows`; a chain of record triggers fired by its events is the ordinary chain (spec p3/07 C7). |
| R27 | **A module writes through the same route.** A module install's service principal (spec p4/02) calls `POST /api/operations` as itself, with its grants, and `kn-sdk-rust`'s `kn-module` gains a `records().transaction(...)` helper that builds the document, sets `Idempotency-Key` from the call's id (spec p4/04's call id) and maps errors by R13's pointers. There is no module-callable database handle (kn-module's rule). A module's collection that is `writableBy: module` is writable only in a request made by that module's principal (R9). |
| R28 | **Bulk jobs stay best-effort per row.** A bulk job (spec p6/09) is deliberately not one transaction (a bad row must not fail ten thousand good rows) and is unchanged: its rows apply per batch with their own results. A tenant that needs "these rows commit together" sends them through this route or a flow. |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | A multi-record write route exists: `POST /api/operations`, JSON:API Atomic Operations with `lid`. | Yes | The job; spec p2/40 D9 reserved the shape. |
| C2 | **Every error is reported, not just the first** (R12), with `/atomic:operations/<i>/…` pointers. | Yes | The extension allows a single error; reporting all gives a client one round trip per fix cycle, at the cost of running past a failed operation in a savepoint. |
| C3 | `dryRun=true` rolls the request back after running it (R15). | Yes | Pre-validation without a second code path: the validation **is** the write. |
| C4 | `Idempotency-Key` on this route: a key row committed with the writes (R16–R19). The existing `IDEMPOTENCY_KEY_REUSED` code gains this use. | Yes | A lost answer must not duplicate money. A request-scoped key store is data, not a reflection of the client's retry policy. |
| C5 | A `GroupCheck` extension point at commit (R22), with none registered here. | no | The ledger's balanced groups and any later cross-record invariant need one place after the last operation and before the commit. |
| C6 | `422 ATOMIC_TOO_LARGE`, `422 ATOMIC_DDL_MIXED` and field codes `lidDuplicate`, `lidUnresolved`, `unsupportedOperation` are new. | Yes | One code per refusal a client can act on. |
| C7 | New settings: `atomic.max-operations`, `atomic.max-body-bytes`, `atomic.max-written-rows`, `atomic.deadline-ms`, `atomic.max-errors`, `atomic.idempotency-ttl-hours`, `atomic.max-stored-response-bytes`; namespace `atomic` added to core's `settingNamespaces`. | no | Rule 1: no limit is a code constant; a tenant or tier may lower an inherited cap. |
| C8 | New tools and catalog entries: the flow tool `record.transaction`, the retention job type `core.atomic.idempotency.retention`. | Yes | Catalog rows in core's package; no per-tenant code. |

## 4. Not ported

Nothing. Not in this slice, each with a route:

- **Relationship operations** (`ref.relationship`, the extension's to-many add/remove). A resource's
  body sets its relationships, which covers every write the platform makes today; a later slice may
  add them, with `409` for a stale to-many.
- **`href` operations.** The `ref` form is enough and avoids a second addressing scheme.
- **Cross-request transactions** (a transaction held open across calls). Never: it ties a database
  connection to a client's patience.
- **Single-record `Idempotency-Key`.** The same store would serve `POST /{collection}`; §5 Q3.
- **A `kn-mcp` tool.** Spec p5/14 lists `bulk_apply` as returning with this row. It is a separate
  PR to kn-mcp (a security path, whole) that maps one MCP call to this route as the caller.
- **Partial success** (apply the good operations). That is a bulk job (R28).

## 5. Open questions

For Craig. Each has my recommendation.

1. **Report all errors, or stop at the first?** R12 runs past failures in savepoints. *Recommend
   all errors*: callers fix a document in one pass. The cost is the work after a failure; the
   dependent-`lid` rule and the error cap bound it.
2. **How long does a key live?** R19 seeds 24 hours, at most 7 days, with the answer stored. A
   longer window stores more bodies; a shorter one reopens duplicates after an outage. *Recommend
   24 hours*, a setting; moving money rarely retries a day later.
3. **Idempotency on single writes too?** The store is shaped for it. *Recommend not in this
   slice*: it changes every create route's contract and test map; do it as one small follow-up
   when a client asks, with the same key row.
4. **Does a module hook learn it is in a dry run?** R15 runs hooks as written. The cleanest is a
   `dryRun` flag in the hook input (spec p4/11 contract), so a hook with side effects can skip
   them. *Recommend adding the flag now* as an optional, defaulted-false member; the contract bump
   is small and prevents real side effects from a validation call.
5. **Where is the transaction limit?** R20's `atomic.max-written-rows` (1000) bounds lock time.
   A payroll-sized request (thousands of results) needs a job or a module. *Recommend 1000* and a
   documented pointer to bulk jobs and batch runs (spec p10/06).
6. **`GroupCheck` registration by modules.** R22 forbids it. A module that wants a commit-time
   invariant would otherwise run arbitrary code inside every tenant's write. *Recommend forbidding*,
   revisit with a sandboxed check type when a real need appears.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R2, R3 | `atomic-operations.spec.ts › the extension is admitted on this route only; the body's shape and limits` | `acceptance/api` (black-box) |
| R4 | `atomic-operations.spec.ts › a lid resolves later operations; duplicate, forward and type-conflicting lids are refused` | black-box |
| R5 | `atomic-operations.spec.ts › operations see earlier writes (add then update, unique check)`; `core_api::atomic::tests::runs_in_order_and_never_reorders` | black-box; kn-core unit |
| R6 | `atomic-operations.spec.ts › results are in order with the single route's resource objects` | black-box |
| R7 | `atomic-operations.spec.ts › each operation runs every stage as the caller: access, field security, rules, seals, quotas`; `core_api::atomic::tests::same_decision_as_the_single_route` (one table of inputs: the route's and the group's answers agree for every stage) | black-box; kn-core unit |
| R8 | `atomic-operations.spec.ts › one instant, one correlation id; history names the caller` | black-box |
| R9 | `atomic-operations.spec.ts › a module-owned collection and a collection the caller cannot write are refused per operation` | black-box |
| R10, R12, R13, R14 | `atomic-operations.spec.ts › every failure is reported with its pointer and nothing is written`; `core_api::atomic::tests::skips_dependants_of_a_failed_add`, `…::error_cap_truncates` | black-box; kn-core unit |
| R11 | `authz_it::module_installs::wasm::module_call_budget_is_per_request` | kn-core integration with an installed WASM hook |
| R15 | `atomic-operations.spec.ts › dryRun answers as a write would and writes nothing` | black-box |
| R16, R17 | `atomic-operations.spec.ts › a retry returns the first answer; two concurrent requests with one key write once`; `core_api::atomic::tests::key_row_commits_with_the_writes` | black-box; kn-core integration |
| R18 | `atomic-operations.spec.ts › a key with another body is 409; another principal's key is a different key` | black-box |
| R19 | `core_api::atomic::retention::tests::bounded_and_uncounted`, `…::oversize_answer_replays_compact` | kn-core integration |
| R20 | `atomic-operations.spec.ts › the operation and body caps refuse the request before it writes`; `records_it::atomic::{the_limits_are_settings, deadline_drops_the_transaction}` | black-box; kn-core integration |
| R21 | `records_it::atomic::deadlock_is_503_without_a_partial_write` | kn-core integration |
| R22 | `core_metadata::group_check::tests::runs_once_after_the_last_operation`, `…::refusal_rolls_the_group_back`, `…::single_write_runs_checks_too` | kn-core unit |
| R23 | `atomic-operations.spec.ts › events commit with the writes and a failed request enqueues none`; `kn_core::outbox_it::atomic_request_events_share_a_correlation_id` | black-box; kn-core integration |
| R24 | `atomic-operations.spec.ts › a config write broadcasts; a definition change mixed with data is refused` | black-box |
| R25, R26 | `record-transaction.spec.ts › a flow step writes N records in the step's transaction and a retried step writes once`; `core_flows::tools::record_transaction::tests::details_hold_every_error` | `acceptance/automation`; kn-core unit |
| R27 | `kn_module::tests::transaction_helper_sets_the_key_from_the_call_id`; `module-records.spec.ts › a module writes a group as itself` | kn-sdk-rust unit; black-box |
| R28 | `bulk-jobs.spec.ts › rows still apply per batch` (unchanged) | black-box |
| C6 | `errors.yaml` check; `core_api::tests::route_table_snapshot` | kn-protocol, kn-core |

Every rule in §2 and every change in §3 has a test above before the slice is built.

## 7. Contracts touched

kn-protocol: `openapi/core/operations.yaml` (new: the one route, the `atomic:operations` and
`atomic:results` shapes, the `ext` media type, `Idempotency-Key` and `dryRun`, `x-kn-tree`),
`errors.yaml` (`ATOMIC_TOO_LARGE`, `ATOMIC_DDL_MIXED`, field codes `lidDuplicate`, `lidUnresolved`,
`unsupportedOperation`; `IDEMPOTENCY_KEY_REUSED`'s description gains this use),
`schemas/flows/record-transaction.v1.json` (the tool's input and output), `metadata/system/records/flow-tools.json`
(`record.transaction`), the `atomic` setting definitions, the retention job type, and the generated
types (`pnpm generate`). `kn-sdk-rust`: `kn-jsonapi` (extension negotiation per route) and
`kn-module`'s helper. `kn-sdk-web`: a request builder. kn-core: a migration for the
`idempotency_key` table (tenant-scoped, unique on tenant, principal and key); the module hook
contract's optional `dryRun` member if Q4 is taken.

## 8. Docs to update

`kn-core/CLAUDE.md` package map and test list, `kn-core/docs/api.md`, `errors.md`,
`kn-sdk-rust` docs (the helper), `specs/p2/40-jsonapi-conformance.md` (D9 now points here),
`specs/p5/14-mcp.md`'s `bulk_apply` row, `inventory/features.yaml`, `specs/p10/README.md` and this
status line.

## Built

What the build changed against this text (2026-12-15), each a decision of the implementer:

- **`ATOMIC_TIMEOUT` (`504`)** is the deadline's code. `REQUEST_TIMEOUT` is `408` in the catalog (module
  routes), so R20's `504 REQUEST_TIMEOUT` became a new code. `meta.limit` is the deadline in ms.
- **`meta.operation` of `OPERATION_NEEDS_APPROVAL`** is the string `atomic-operations` (R13 says an
  integer; R8's refusal names the request, not an operation). Every other atomic error carries the index.
- **Collections that need their own transaction preparation** (`Gate::borrows` false: users, org
  assignments, profiles and permission collections, the UI-input collections, a metadata guard) are
  `403 FORBIDDEN` at their operation (R9). R24's config writes are the plain config collections
  (`global-picklists`, `seal-rules` and the like); a definition change (`collections`, `fields`) is
  `ATOMIC_DDL_MIXED` next to any other operation and is not otherwise run by this route.
- **The flow tool's schema** is `schemas/flows/tools/record.transaction.v1.schema.json` (the repo's
  convention), not `schemas/flows/record-transaction.v1.json`. A flow's `record.transaction` shares the
  engine; each operation runs as the matching record tool call (flow access per collection), and
  the module-call budget is per operation there (one `WriteSession` per call), per request on the route.
- **Retention** is a hours-based `Log` (`Unit::Hours`) in `core_jobs::retention`; its test is
  `kn_core::records_it::retention::idempotency_keys_go_after_their_window_in_hours`.
- **Q4 (the hook's `dryRun` flag).** WASM components can import
  `kn:extension/write-context@1.0.0` and call `dry-run()`. The Rust guest SDK exposes it as
  `Write::is_dry_run()`. Existing compiled components continue to use the same write record and
  exports. JavaScript guest hooks receive the same flag as `write.dryRun`.
- **`kn-sdk-web`** has the pure request builder and error mapper (`@kn/sdk` `atomic.ts`); the HTTP client
  does not send the extension media type yet (no consumer).
- **Not run here:** `acceptance/api/tests/atomic-operations.spec.ts` and
  `acceptance/automation/tests/record-transaction.spec.ts` need a stack; `module-records.spec.ts` does not
  exist in this tree, so R27's black-box case is the SDK unit test only. Not built as separate tests:
  `module_call_budget_is_per_request` (the budget is the shared `WriteSession`'s, covered by the engine
  passing one session), `deadline_drops_the_transaction` and `deadlock_is_503_without_a_partial_write`
  (the route drops the transaction on the timeout and `db_error` maps the deadlock; both are plain
  dropping and mapping, with no test of their own).

Later: [p8/32](../p8/32-nested-create.md) is the first UI consumer (a create form with its lines), and a result
carries optional `meta.validationWarnings`; a stored compact replay drops it.
