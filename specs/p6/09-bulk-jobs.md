# P6.09 — Bulk record jobs: `bulk-jobs`, per-row results and the `core.records.bulk` queue kind (security)

> **Status:** ✅ Built 2026-11-23: [#819](https://github.com/kelta-io/kn-dev/pull/819), merged after Craig's review. The
> gaps §10 listed (the revoked-credential check, the crash, timeout, busy and pool-of-one tests,
> the pages' Cancel and Download, the served `file` input, the streamed CSV) were closed on
> 2026-12-06 (§10, the lines dated 2026-12-06). In the Phase 6 gate list since 2026-12-08: the group
> `bulk-jobs` (spec p6/11 C9), its 36 cases; not gated until that group passes its pair. On
2026-12-12 the collection's agent tag was corrected from `write: direct` to `never` `refused` (C4),
which spec p9/01 C10's check found. Drafted 2026-11-23. Craig decided on 2026-11-23 to build slices 08 and 09 in
> Phase 6 although no tenant due to move uses them (`README.md` → Decisions, Q1 had left them
> `later`). §5 holds this slice's product questions. **Security slice**: the reviewer bot reviews
> this spec on its PR, and §9 records the disposition of each finding. Its code PRs write records
> as a user who is not on the request (C2), so they touch security paths: core-authz (the run
> identity, C2), `core-metadata/src/pipeline.rs` (the `BULK` request, C19), and the new paths of
> §7 → Security paths. They wait for Craig's review (CLAUDE.md rule 10).
> **Repos:** kn-core, kn-protocol, kn-shell, kn-dev (`acceptance/`) (monorepo directories).
> · **Extractor session:** p6/09 extraction, 2026-11-23 · **Implementer session:** a later
> session, not this one.
> **Reference:** `kelta-io/kelta` at `2fe937b2c8a1649e5d80c64e7c352473b20c64f9` (checkout
> `~/GitHub/emf`). Trust the code at that SHA over any doc. It shows what users need done, not how
> Kelta Next does it.

Reference prefixes: W = `kelta-worker/src/main/java/io/kelta/worker`, UI = `kelta-ui/app/src`.
Short names: `BOC` = `W/controller/BulkOperationsController.java`, `BOS` =
`W/service/BulkOperationService.java`, `BJP` = `W/service/BulkJobProcessorService.java`, `BJR` =
`W/repository/BulkJobRepository.java`, `CIS` = `W/service/CsvImportService.java`. Kelta Next
prefixes: KC = `kn-core/crates/kn-core/src`, P = `kn-protocol/`.

## 1. Scope

Inventory rows: `dataops.bulk-jobs` (this slice turns it `port`, Phase 6) and
`dataops.csv-import`, merged here (`README.md` → Cut or merged: a CSV import is an insert job from a
CSV file). `dataops.data-export` and `dataops.mass-edit` stay `later`; this slice keeps their seam
(§4). `dataops.dedup-merge` stays `later` and is not touched.

A user changes many records of one collection from a file. They upload a CSV, JSON or Excel
(`.xlsx`) file and pick an operation: **insert**, **update**, **upsert** or **delete**. The
platform checks the file at once and answers with a job. A worker then applies the rows in file
order, a batch at a time. Each row is one record write **through the write pipeline, as the user
who created the job**: their object grants, field security, owner scope, validation rules, quotas
and hooks apply to every row, exactly as if they had sent that row to the record API (C2, C3).
Each row gets a result (succeeded or failed, with error codes, never values), and the results
download as CSV. The user can cancel a job between batches.

Today's bulk jobs bypass all of this: they need `MANAGE_DATA` and then write through the query
engine with no per-record authorization and no write field security (inventory note on
`dataops.bulk-jobs`; `BOC:69-95`, `BOS:113-146`). README → Each module explains why this is core
and not a module: a module runs as its own principal and would hold every grant, which is the
bypass again.

The slice adds:

- the system collections **`bulk-jobs`** (a job: its operation, collection, file facts, status and
  counts) and **`bulk-job-results`** (one row per data row of the file), and the related link
  `GET /{slug}/api/bulk-jobs/{id}/results`, which also answers CSV (C12);
- the job's create check: the file is decoded, parsed and checked against the collection and the
  caller before a job exists (C5–C8), so a bad file never becomes a failed job;
- the queue kind **`core.records.bulk`**: one queue job applies one batch in one `TenantTx`, writes
  each row's result with it, and enqueues the next batch in the same transaction (C9–C11);
- the system permission **`BULK_RECORD_JOBS`** (C4) and the `bulk.*` settings (C13);
- the retention type `core.bulk-jobs.retention` (C15) and the audit events `bulk-job.*` (C16);
- the seeded app pages: the jobs list, a job's detail with its results and the new-job form, as
  views (C17), with one new shell component, `kn.file-input` (C18).

Black-box cases: `acceptance/automation/tests/bulk-jobs.spec.ts` with `support/bulk.ts`,
`forSlice('p6/09')`: drafts that typecheck and list. Routes, attribute names and error codes are
this spec's; the implementer may correct a case in the slice's PR with the spec. The Phase 6 gate
runs them as the group `bulk-jobs` (spec p6/11 C9, 2026-12-08). Their first run on a stack (that PR)
corrected six cases, none of them a rule: `fileSha256` is not asserted (review B2 dropped it); the
three member cases use a user of a custom profile of their own (`bulkMember`), since a built-in
profile's system permissions cannot change (spec p2/04); the history case sets `trackHistory` on
its collection (spec p2/30); the retention case reads `/api/admin/settings/{key}`.

### Production usage (read 2026-11-23, aggregates only)

Read-only aggregates from the reference's production control-plane database, in one `BEGIN READ
ONLY` transaction: counts only, no tenant identifiers, no values.

| Table | Rows | Detail |
|---|---:|---|
| `bulk_job` | 1 | 1 tenant (not one of the three due to move). One `UPSERT` by an external id field, `application/json`, 5 records, batch size 100, created 2026-09-14; 0 in the last 30 days. Payload 748 bytes. |
| `bulk_job_result` | 5 | All 5 rows `FAILURE`. |
| `POST /api/collections/{name}/import/csv` | 0 requests in 30 days (inventory `usage`) | |

So the job exists for one-off data loads and fixes. Nothing in prod constrains the limits below;
they are today's (10 000 rows, `BOC:40`, `CIS:30`) as seeded defaults an operator can move.

### Terms

| Term | Meaning |
|---|---|
| job | One row of `bulk-jobs`: one file, one collection, one operation. |
| owner | The user who created the job (`createdBy`). Every row is written as the owner (C2). |
| data row | One row of the file below the header (CSV, `.xlsx`) or one element of the top-level array (JSON). Numbered from 1 in file order: `row`. A spreadsheet shows data row `n` as sheet row `n + 1`. |
| column | A header cell (CSV, `.xlsx`) or a member name (JSON). Each names a field of the collection by its API name, or is `id`. |
| match field | The field that finds the record a row of `update`, `upsert` or `delete` acts on: `id` or a field that is unique on its own (C7). |
| batch | Up to `bulk.batch-size` consecutive data rows, applied by one queue job in one `TenantTx` (C9). |
| cursor | `rowsProcessed`: every data row up to it has its result committed. |

### The job (`bulk-jobs`)

A core system collection, `kind: log`, table `bulk_job` (tenant-scoped, RLS). Served as JSON:API
resources of type `bulk-jobs` by the generic record routes (spec p1/08), so list, get, `filter`,
`sort`, `page`, sparse fieldsets and `include=createdBy` work as on any collection.
`readPermission` and `writePermission` `["BULK_RECORD_JOBS"]`. Owner scope (spec p2/25): `owner:
{field: "createdBy", scope: "ALL"}`, so a user reads and cancels only their own jobs, and a holder of
`VIEW_ALL_DATA` (reads) or `MODIFY_ALL_DATA` (cancel) reaches every job of the tenant, but only of
collections they may read (`collectionRef`'s `readThrough`), and never more of the file than C22 serves.
The job's own system-maintained fields (status, counters, timestamps) are written only by
`PlatformWriter::BULK_JOBS` (scope: those fields of `bulk-jobs`), once per batch, through the pipeline:
each batch publishes one record event of the job, which the seeded pages follow live (C17). Never config:
not in the tree, a bundle or an export (spec p3/01 C17). Its agent tag (spec p8/04 R7) is
`{read: true, write: never, reason: refused}`: C4's permission is not delegable, so no delegated
write could pass.

| Attribute | Type | Rule |
|---|---|---|
| `operation` | enum | Required at create, immutable: `insert`, `update`, `upsert`, `delete`. |
| `collection` | string | Required at create, immutable: the API name of a user collection (C6). Collection names are immutable (spec p1/03). |
| `collectionRef` | to-one `collections` | Set by the server at create: the collection's id. A `LOOKUP` with `readThrough` (spec p2/28 C13), so a job is readable only by someone who may read its collection. Each batch compares it with the live collection (C9), so a collection deleted and recreated under the same name is `COLLECTION_GONE`. |
| `matchField` | string or null | Immutable. `insert`: must be absent or null. Others: default `id`; else a unique field (C7). |
| `delimiter` | string | CSV only, immutable: one of `,` (default), `;`, `\t`, `\|`. Refused (`400 bulkDelimiterNotAllowed`) with another format. |
| `file` | object | **Input-only** (core-api `RecordExtension`, spec p3/05 stage B), required at create, never stored as given and never served: `{name, mediaType, content}` (C5). |
| `fileName` | string | From `file.name`, cleaned as spec p6/04's attachment name (NFC, path removed, control and bidi characters removed, 1–255). **Served to the owner only** (C22): another reader gets `null`. |
| `format` | enum | `csv`, `json` or `xlsx`, from `file.mediaType`. |
| `fileBytes` | integer | The decoded size. |
| `columns` | array of string | The file's columns, in file order, as accepted at create. Served per reader (C22): a column naming a field the reader may not see is left out. |
| `dryRun` | boolean | Immutable, default `false`. **Depends on §5 Q1**: C21. |
| `status` | enum | `QUEUED`, `RUNNING`, `COMPLETED`, `FAILED`, `CANCELLED` (→ Lifecycle). Writable only to `CANCELLED` (C14). |
| `errorCode` | string or null | Set with `FAILED` only: `ACTOR_UNAVAILABLE`, `CREDENTIAL_REVOKED` (C2), `COLLECTION_GONE` (C9), `TIMEOUT`, `EXHAUSTED`, `ABANDONED` (C11). |
| `rowsTotal` | integer | Data rows in the file. |
| `rowsProcessed`, `rowsSucceeded`, `rowsFailed` | integer | The cursor and its split; `rowsProcessed = rowsSucceeded + rowsFailed`. |
| `startedAt`, `finishedAt`, `cancelledAt` | timestamp or null | |
| `createdBy` | to-one `users` | The owner; set by the server. |
| `cancelledBy` | to-one `users` or null | |
| `results` | to-many `bulk-job-results` | `inverseName` of the result's `job`; its related link is C12's route. |

Every attribute but `status` (to `CANCELLED`) is system-maintained or immutable after create: a
`PATCH` of another member is `400` as on any collection (`readOnly`, `immutable`).

### The result (`bulk-job-results`)

A core system collection, `kind: log`, table `bulk_job_result` (tenant-scoped, RLS), type
`bulk-job-results`. Written only by the batch's store, as spec p3/03's engine writes
`flow_run_step` rows: plain inserts in the batch's `TenantTx`, **no pipeline, no history and no record
event** (100 000 results would otherwise double the outbox, search and realtime load); every API
write is `403 READ_ONLY_COLLECTION`. The pages refresh results on the job's per-batch record event. Read rights
follow the job's: `readPermission` `["BULK_RECORD_JOBS"]` and the same owner scope, on its own
`owner` field (a `LOOKUP` to `users`, system-maintained, copied from the job's `createdBy`), so a
result is readable exactly when its job is.

| Attribute | Type | Rule |
|---|---|---|
| `job` | to-one `bulk-jobs` | Required. Unique with `row`. |
| `collectionRef` | to-one `collections` | The job's; `readThrough`, as on the job. |
| `owner` | to-one `users` | The job's owner; the owner-scope field. |
| `row` | integer | The data row, 1-based. |
| `outcome` | enum | `SUCCEEDED` or `FAILED`. |
| `action` | enum or null | `created`, `updated`, `deleted` on success; null on failure. |
| `recordId` | string or null | The record written, on success; for a failed row, null. Served per reader (C22): `null` for a record outside the reader's read scope. |
| `errors` | array | On failure: `[{code, pointer, rule?}]`, the codes and pointers the record API would answer for that write (spec p3/06 C6's list), with pointers rewritten from `/data/attributes/<field>` and `/data/relationships/<field>` to `/<column>`; `rule` is a validation rule's name. **Never a value**: no `detail`, no message that can echo input. Served per reader (C22): an entry whose pointer names a field the reader may not see is left out, and so is `rule` for a reader without `MANAGE_VALIDATION_RULES`'s read of rules. |

### Lifecycle

```
create (C5–C8 pass) ──► QUEUED ──first batch claimed──► RUNNING ──last batch──► COMPLETED
                          │                               │
                          ├──cancel──► CANCELLED ◄──cancel (between batches)
                          │                               │
                          └──actor or collection gone at a batch's start──► FAILED (errorCode)
                                                          └──batch gives up after its retries──► FAILED TIMEOUT / EXHAUSTED / ABANDONED
```

`COMPLETED` means every data row has a result; `rowsFailed` may be anything. A final job
(`COMPLETED`, `FAILED`, `CANCELLED`) never changes again, and its parsed rows are deleted in the
transaction that makes it final (C9). Rows a committed batch wrote stay written whatever the job's
end: a job is not a transaction over the file (§3 C9).

### Routes

All under the tenant base, JSON:API 1.1 (CLAUDE.md rule 2) except C12's CSV answer.

| Method | Path | Does |
|---|---|---|
| POST | `/{slug}/api/bulk-jobs` | Create (C5–C8): `201` with the `QUEUED` job. |
| GET | `/{slug}/api/bulk-jobs`, `…/{id}` | The generic read (owner scope). |
| PATCH | `/{slug}/api/bulk-jobs/{id}` | Cancel: `{status: "CANCELLED"}` only (C14). |
| DELETE | `/{slug}/api/bulk-jobs/{id}` | A final job; its results are purged in batches (C14). |
| GET | `/{slug}/api/bulk-jobs/{id}/results` | The job's results: JSON:API, or CSV on `Accept: text/csv` (C12). |
| GET | `/{slug}/api/bulk-job-results` | The generic read (owner scope). |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A job applies one of four operations to one collection: insert, update, upsert, delete. Anything else is refused at create. | `BOC:43`, `:122-126`, `BOS:111-147` |
| R2 | The rows come from an uploaded CSV or JSON file (an array of objects). CSV values are strings, coerced per field; a JSON file carries typed values. | `BOC:163-216`, `CIS:176-221` |
| R3 | An empty file, a file that does not parse, or a missing collection is refused at create, before a job exists. | `BOC:181-224` |
| R4 | A file has at most 10 000 rows; more is refused at create. | `BOC:40`, `:203-207`; `CIS:30` |
| R5 | The job runs in the background, in batches, and reports progress: total, processed, succeeded and failed counts, and its status. | `BOS:76-108`, `BJR:87-130` |
| R6 | Rows are independent: a failed row does not stop the job or undo the others. Each row's result names its row number, the record id and the error. | `BOS:85-97` |
| R7 | `update` and `delete` find the record by `id`; a missing record fails that row. | `BOS:117-139` |
| R8 | `upsert` finds the record by `id` or by an external id field; it updates a match and inserts otherwise. | `BOS:153-197` |
| R9 | The results list by page and by outcome, and download whole as CSV, streamed in pages. | `BOC:341-458` |
| R10 | A queued or running job can be aborted; a final one cannot (`422` today). | `BJR:135-141`, `BOC:466-493` |
| R11 | Jobs are tenant data: one tenant never sees another's jobs or results. | `BJR` (every query by tenant), RLS (`V202`) |
| R12 | Creating and aborting a job are security-logged with the user, the job, the operation and the row count. | `BOC:259-260`, `:489-490` |
| R13 | Each job runs once even with several workers. | `BJR:71-84` (`FOR UPDATE SKIP LOCKED`) |

## 3. Deliberate changes

### Who acts

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Core, no module.** Bulk jobs are a core system collection and a core queue kind in kn-core (crate module `KC/bulk_jobs.rs`, `bulk_jobs/`). | no | README → Each module: a module's writes are its service principal's, which holds every grant: today's bypass by another name. |
| C2 | **Every row is written as the job's owner, checked again for every row.** The job stores the owner's user id and no `actorVia` (C4 makes the permission non-delegable). It stores **no token, assertion or session**. Each batch builds the owner's identity with core-authz's one run-identity constructor (spec p3/06 C2: the tenant and the user id, `platform_admin = false`, no `amr`, no client), whose source-scan pin gains `bulk_jobs::batch` beside the record tools. Before the batch's first row, the engine checks the owner as p3/06 C2 checks a run's actor, plus the permission: an `ACTIVE` user of the job's tenant whose current profile holds `API_ACCESS` and `BULK_RECORD_JOBS`, in a routable tenant. Otherwise the job becomes `FAILED` `ACTOR_UNAVAILABLE` and no row of that batch runs. The record entry reads the caller again for each row (C3), so a profile, grant, field-security or owner-scope change applies from the next row that reads it. With no `amr`, every rule that asks treats the owner as a PAT (spec p2/31 R32), whatever the creating request was. **The creating credential** (review S5): a job created with a personal access token or a connected app's token records it (`credential`: `{kind: pat \| app, id}`, server-only, never served). Each batch checks it is still live: the PAT not revoked (its revoke marker, spec p2/01; an expiry after creation does not stop the job), the connected app neither deleted nor suspended (spec p5/08). Otherwise the job becomes `FAILED` `CREDENTIAL_REVOKED`. A job created in a browser session (`amr` `oidc`) records none. | yes | **The caller's token lifetime stops mattering**: an access token lives minutes and a job may run for hours, but the job never needed the token, only the identity whose current rights decide every row. Deactivating the user or removing the permission stops the job at its next batch. Revoking a leaked PAT or switching an app off stops what it started, which an unchecked job would not. This is how a flow run acts as its actor (p3/06 C2). |
| C3 | **One write path: the record entry, as the record API runs it.** Each row calls the record entry split at the transaction (spec p3/06 C3) with a new `Origin::Bulk`: inside the batch's `TenantTx`, in a savepoint per row, the entry locks and reads the caller, resolves the collection, and runs the read-only check, access, field admissions, the authorization fence, the operation and the definition check. `Origin::Bulk` requires `API_ACCESS` as a tool does, takes no flow-access check (`collections.flowAccess` is about flows), reads without field keys, and admits only collections `Gate::borrows` admits (review S6). The write goes through the pipeline with every stage: field admission, coerce, defaults, module before-save hooks, validation, validator hooks and module validators, validation rules (8a), quotas (8b), stamp, store, effect hooks, rollups, history and the record event. The row's result is the entry's answer, mapped as the result table says. No stage is copied, skipped or weakened: no `Actor::Platform`, no `WORKFLOW` lift of system-maintained fields, no `MANAGE_DATA`-style bypass. A row the owner could not write by `POST`, `PATCH` or `DELETE` on the record API fails with the code that request would get. What each column does per operation is C23. | yes | The slice's reason to exist (inventory note: "Writes gated on MANAGE_DATA bypass per-record Cerbos and write-FLS"). One entry is how kn-core keeps every write path honest (p3/06 C3). |
| C4 | **The permission `BULK_RECORD_JOBS`** ("Run bulk record jobs: insert, update, upsert or delete many records from a file. Each row is checked as you."), category `Data & Reporting`, `setupGrade: false`, `delegationGrantable: false`, granted by core's package to the seeded `System Administrator` profile only (§5 Q3). It is `bulk-jobs`' read and write permission and is checked again at every batch (C2). It never widens access: it only admits the job; every row needs the owner's own rights. Not delegable, so a delegated caller (spec p5/01, e.g. kn-mcp acting for a user) cannot create a job, and a job never needs an `actorVia`. **The agent tags say so** (spec p8/04): `createBulkJob` and `listBulkJobResults` are `never` `refused`, and so is the collection's `agent.write` (a `direct` tier would promise a delegated create or cancel that the meet always refuses; spec p9/01 C10 checks no collection does). Not `plan` either: p8/04 tagged the create `never`, not `plan` (Craig, 2026-12-01), and the collection follows its routes; a person starts a job in their own session. | yes | A file of ten thousand deletes is a different risk from one delete, though each row is checked: the permission says who may act at that scale. Today's gate is `MANAGE_DATA` (`BOC:48`), which in today's model also meant the bypass. |

### Create

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C5 | **The file travels in the create request, base64 in a JSON:API attribute.** `POST /{slug}/api/bulk-jobs`, `{data: {type: "bulk-jobs", attributes: {operation, collection, matchField?, delimiter?, dryRun?, file: {name, mediaType, content}}}}`. `mediaType` is one of `text/csv`, `application/json`, `application/vnd.openxmlformats-officedocument.spreadsheetml.sheet` (else `400 enum` at `/data/attributes/file/mediaType`). `content` is the file's bytes in standard base64 with padding (RFC 4648 §4; else `400 contentEncoding` at `/data/attributes/file/content`). The decoded size must be at most `bulk.max-file-bytes` (else `422 BULK_FILE_TOO_LARGE` at `/data/attributes/file/content`, `meta.limit`). **Body cap** (review S8): `settings::RouteBodyCap` gains an optional `derive: fn(u64) -> u64` beside `setting`; this route's is `ceil(4 × ceil(n / 3) × 33 / 32) + 65536` of `bulk.max-file-bytes` (the `33/32` margin covers a client that escapes `/` as `\/`), read before the body; over it, `413 PAYLOAD_TOO_LARGE`. Its edge route is an explicit `routes.json` entry for `POST` only on `/{slug}/api/bulk-jobs` (the generic `GET` is not shadowed; the route-table snapshot changes, rule 7), `maxBodyBytes` 70 MiB (the derived cap at the setting's maximum), `timeouts.readMs` 120000. **Memory** (review B4): `file.content` is taken from the body as a borrowed string, not a re-serialised `Value` (`RecordExtension::take` gains a borrowed form), decoded once, and parsed by a streaming reader per format (C8); a JSON file is read row by row (`serde_json` `StreamDeserializer` over the array's elements), never as one `Value` tree. At most `bulk.max-concurrent-creates` creates parse at once per process (a semaphore taken before the body is read); over it, `503 BULK_BUSY` with `Retry-After: 2`. The decoded bytes are never stored: the job keeps `fileName`, `format`, `fileBytes` and the parsed rows (C9). | yes | JSON:API 1.1 has no upload; a file as an attribute value is how config plans already carry files (`/api/admin/config/plans`, spec p2/31, with its own body cap). One request makes the job atomic: no half-created job waiting for a file, no second upload route, no object store needed for files this small (today's are under 1 KiB). kn-files (spec p6/04) is for files kept on records; this file is input, consumed at create. |
| C6 | **The collection and the caller are checked before the file; the file is parsed with no transaction open.** Answers, in order, the first failure answering and nothing written: (1) the body's shape (`400` at the member's pointer); (2) `collection` names a user collection the caller may read (else `400 reference` at `/data/attributes/collection`, the same answer for one that does not exist and one the caller cannot read); a system collection is `400 bulkCollectionNotAllowed` there; (3) the operation's object grant on that collection, from the caller's profile: `create` for `insert`, `edit` for `update`, `create` and `edit` for `upsert`, `delete` for `delete` (else `403 FORBIDDEN`); (4) `matchField` (C7); (5) the active-job limits, counted before the parse as an early answer: fewer than `bulk.max-active-jobs` jobs `QUEUED` or `RUNNING` in the tenant and fewer than `bulk.max-active-jobs-per-user` of the caller's (else `409 BULK_JOB_LIMIT` with `meta.limit` and `meta.scope` `tenant` or `user`); (6) the file (C5, C8). **Work order** (review B4): checks 1–5 run in a read-only `TenantTx` that is then closed; the file is decoded and parsed with no transaction and no pooled connection held; then one `TenantTx` takes the tenant's bulk lock (`pg_advisory_xact_lock` with class `0x6b6e626a` (`knbj`) and the tenant's key), counts the active jobs again (the same `409` if a concurrent create took the last slot), and writes the job, its rows, its audit event and its first queue job (C9). A caller with a create-only grant who cannot read the collection cannot run a job, though they could `POST` a record (review N12): a job's results and progress are reads of the collection's records. | yes | A refusal that needs no parsing comes first, and the parse holds no connection or lock. The second count under the lock closes the race between two creates. The early grant check is a courtesy: every row is checked again (C3). |
| C7 | **A match field finds at most one record.** `matchField` is `id` (the default for `update`, `upsert`, `delete`) or a field of the collection that is unique on its own: `uniqueConstraint: true` on the field, or a `uniqueConstraints` entry of the collection (spec p2/05) of exactly that one field. Checked in this order (review N5): an unknown field or one hidden from the caller is `400 reference`; then a field that is not unique is `400 bulkMatchFieldNotUnique`; any value for `insert` is `400 bulkMatchFieldNotAllowed`, all at `/data/attributes/matchField`. The match field needs read access only: it is never written by `update` or `upsert` (C23). A row's match is a read as the owner (the record API's list with `filter[<matchField>][eq]=<value>`, read scope applied, at most 2 rows read): no match, or a match the owner cannot read, is the same `NOT_FOUND`; more than one match (the field lost its uniqueness mid-job, review S3) fails the row `MATCH_AMBIGUOUS`; an empty match cell fails it `MATCH_EMPTY`, except for `upsert` by `id`, which inserts. `update` and `delete` fail a row with no match; `upsert` inserts it. For `upsert` by `id`, a row whose `id` matches nothing fails `NOT_FOUND` (ids are the server's, so an upsert never creates a chosen id). An `upsert` whose match is a record hidden from the owner inserts and fails on the unique constraint (`UNIQUE_VIOLATION`), which tells the owner a record with that value exists: the same thing a `POST` of that value tells them today (review N4). | yes | Today's upsert by external id takes the first of page 1 of a non-unique filter (`BOS:177-187`): two matching records make the target depend on sort order. A unique field makes "the" record well-defined. |
| C8 | **The file is parsed and checked whole at create.** Rules per format: <br>**CSV**: RFC 4180 with `delimiter`, UTF-8 (one leading BOM dropped; invalid UTF-8 is `bulkFileInvalid`), the first record is the header, quoted fields may hold the delimiter, quotes and line breaks, `\r\n` or `\n`, a trailing empty line ignored, every record with the header's cell count (else `bulkFileInvalid` with `meta.row`). No comment or section lines (today's `#` skip, `CIS:221`, is dropped). <br>**JSON**: RFC 8259 I-JSON, a top-level array of objects, read element by element (C5); a member's value is a string, number, boolean, null or an array of strings (a multi-picklist); anything else is `bulkFileInvalid` with `meta.row`. The columns are the union of the members' names in first-seen order. <br>**`.xlsx`** (§5 Q2; review B3): the first worksheet, read with `calamine`'s streaming cell reader (`worksheet_cells_reader`), never `worksheet_range`, which allocates the dense rectangle from the first to the last cell. A cell whose row is past `bulk.max-rows + 1` or whose column is past `bulk.max-columns` is `bulkFileInvalid` (`meta.reason: "too-large"`) before anything is allocated for it. Every zip entry is inflated through a counting reader: more than `bulk.xlsx.max-uncompressed-bytes` actually inflated, in one entry or in total, or more than `bulk.xlsx.max-entries` entries, is the same refusal; the sizes the archive declares are never trusted. The shared-strings table counts toward the inflated bytes. The first row is the header; a cell's value is its stored value (a formula's cached result); a date or time cell becomes an RFC 3339 date or date-time string, a number its JSON number (an integral float such as `1.0` becomes the integer `1`), a boolean its boolean, an error cell `bulkFileInvalid` with `meta.row`; rows after the last non-empty row are ignored. <br>**Every format**: at least one data row (else `400 bulkFileEmpty`); at most `bulk.max-rows` (else `422 BULK_TOO_MANY_ROWS`, `meta.limit`); at most `bulk.max-columns` columns; each column is unique (`bulkColumnDuplicate`), at most 255 characters, and is checked against the caller's view of the collection: a field that does not exist or is hidden from the caller is `400 bulkColumnUnknown` with `meta.column` (the header text, the caller's own input); a field the caller can see but not write (read-only by field security, system-maintained, a formula, rollup or auto-number, an `immutable` field on `update` or `upsert`) is `400 bulkColumnNotWritable`; an `encrypted` or `secret` field (spec p2/21) is `400 bulkColumnProtected` (review B1: the parsed rows are stored until the job ends, C9, and must never hold such a value in plain JSON); `id` is refused for `insert` (`bulkColumnNotAllowed`); the match field's column must be present for `update`, `upsert` and `delete` (`bulkMatchColumnMissing`); a `delete` file holds the match column only (`bulkColumnNotAllowed` for any other). Errors are at `/data/attributes/file/content` and never quote a cell. <br>**Cells**: an empty CSV or `.xlsx` cell, or a JSON member that is absent, leaves the field out of the row's write (unchanged on update, the default on insert); a JSON `null` clears it. A CSV string becomes the field's JSON value by its storage type's text rule before the pipeline coerces it (`core_catalogs::field_types::StorageType::from_text`, new): decimal numbers with `.` and no grouping, `true`/`false`, ISO dates and RFC 3339 date-times, a multi-picklist's values split on `;`, a reference's target id. A cell that does not convert fails its row at run time with the code the pipeline would give (`400 type`), never the create. | yes | R2, R3, R4. Checking the file whole means a typo in a header or an unreadable file is one `400` at once, not ten thousand failed rows. Columns are checked against what the caller may see and write, so a column cannot reveal a hidden field, and a column no row could write is refused once instead of per row. Excel import is ROADMAP's P6 line (library pick `calamine`). The empty-cell rule keeps a sparse spreadsheet from wiping fields. |

### Running

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C9 | **The parsed rows are stored; each batch commits its rows, their results, the cursor and its own queue job together.** At create, in one `TenantTx` (C6's last step): the job row (`QUEUED`), its parsed rows in `bulk_job_row` (tenant-scoped: `tenant_id`, the `tenant_isolation` policy, RLS enabled and forced, like `bulk_job` and `bulk_job_result`; `job_id`, `row`, `cells jsonb`: the row's column values, already converted for JSON and `.xlsx`, strings for CSV; never a protected field's value, C8), the audit event (C16) and the first queue job `core.records.bulk` `{jobId, cursor: 0}`. A queue job claims (spec p3/01 C1: the claim in its labelled `PlatformTx`, then the job's own `TenantTx`) and, in that one `TenantTx`: locks the job row; does nothing (and completes) if the job is final or the payload's `cursor` differs from `rowsProcessed` (a stale queue job, review S2); checks the owner and the credential (C2) and that the collection with the stored `collectionRef` id still exists under that name (else `FAILED` `COLLECTION_GONE`, review S3); sets `RUNNING` and `startedAt` on the first batch; reads rows after the cursor until `bulk.batch-size` rows or `bulk.batch-max-seconds` have passed, whichever comes first (review S1); applies each in its own savepoint (released on success, rolled back on failure) and inserts its result; advances the counters; and either enqueues the next batch `{jobId, cursor: <new>}` (C10's pacing) or, after the last row, sets `COMPLETED` and `finishedAt`, deletes the job's `bulk_job_row` rows and writes the audit event; then **completes its own queue job in the same transaction** (`kn_jobs` `Job::complete` on the transaction) and commits. | yes | **Idempotency after a crash**: a row's write, its result, the cursor, the next queue job and this queue job's completion commit or roll back together. A crash, a lost lease or a timeout before the commit undoes the whole batch, and the re-claimed job starts again at the same cursor; after the commit, exactly one queue job carries the job on, and any copy left by a failure is stale by its cursor. So each row's **database effects** apply exactly once and each row has exactly one result (`UNIQUE (job_id, row)` on `bulk_job_result` is the backstop). Every database side effect of a row is in the transaction: the record event and audit through the outbox (rule 8), effect hooks on the write's `Tx`. Module before-save hooks and validators are called again when a batch is retried: they run at least once per row, as for any write the API retries (spec p4/11). Today a crash mid-job leaves it `PROCESSING` forever and its rows half-applied with no results (`BJP:52-66`). |
| C10 | **Batch size, pacing and fairness are settings.** `bulk.batch-size` rows per batch (C13). After a batch of `n` rows that took `t` seconds, the next batch's `runAt` is `now + max(0, n / bulk.rows-per-second − t)`, so a job writes at most that rate on average. At most `bulk.max-active-jobs` jobs per tenant (C6), and the queue's own `jobs.max-concurrent-per-tenant` (spec p3/01 C14) bounds the batches running at once. A batch takes no edge rate-admission debit (spec p2/18): the rate setting is the one throttle, visible and tunable per tenant. | no (pace) | Rule 1. One batch per queue job keeps leases short, lets another tenant's work interleave, and makes cancel take effect within one batch. Debiting each row from the owner's interactive admission budget would starve their own requests while a job runs. |
| C11 | **A batch has an enforced timeout and a bounded retry** (rule 8, spec p3/01 C11, C12): the queue kind's `timeoutSeconds` is `bulk.batch-timeout-seconds`, which must be at least twice `bulk.batch-max-seconds` (a cross-setting check `x-kn-check: at-least-twice`, new, on the timeout); a batch past it is cancelled and its transaction rolled back. The kind retries a transient failure (`Record.Busy`'s codes for the whole batch: authorization not converged, `DATABASE_BUSY`, an audit lane closed) with `bulk.batch-retry.max-attempts` attempts and `bulk.batch-retry.backoff-seconds`, doubling; a timed-out batch counts an attempt. When the queue gives up (`kn_jobs::GiveUp`), the job is `FAILED` with `TIMEOUT` (`TimedOut`), `EXHAUSTED` (`Exhausted`: the last attempt was busy) or `ABANDONED` (`Abandoned`: a replica lost the lease), and its `bulk_job_row` rows are deleted. If that give-up write itself fails and the queue job is moved to `job_queue_dead`, the retention type's first step (C15) ends the job: a `QUEUED` or `RUNNING` job with no live queue job for longer than `bulk.batch-timeout-seconds` × 2 becomes `FAILED` `ABANDONED`. A per-row `Record.Busy` code (a row's own `DATABASE_BUSY`) fails the batch, not the row, so it is retried rather than recorded. Each row's statements run under the tenant's statement timeout as on the API. | yes | Today has no timeout and no retry (`BJP:37-66`). Every way a queue job ends now ends the bulk job too, so no job holds an active slot or its stored rows forever. |
| C12 | **Results as JSON:API or CSV, from one route.** `GET /{slug}/api/bulk-jobs/{id}/results` (a static route beside the record routes, as spec p3/03's `flow-runs/{id}/steps`; the route-table snapshot changes, rule 7): a caller without `BULK_RECORD_JOBS` is `403 FORBIDDEN` (the collection's read permission, as on any route of it); a job the caller cannot read (owner scope, `readThrough`) is `404 NOT_FOUND`. With no `Accept`, or one that admits `application/vnd.api+json` (exactly, or through `application/*` or `*/*`): a JSON:API collection of `bulk-job-results` ordered by `row`, with `page[size]` (default 100, at most 1000), `page[number]`, `filter[outcome]` and `links`, served per reader (C22). With an `Accept` that names `text/csv` and not the JSON:API media type: `200 text/csv; charset=utf-8; header=present`, `Content-Disposition: attachment; filename="bulk-job-<id>-results.csv"`, `Cache-Control: no-store`, `X-Content-Type-Options: nosniff`, streamed in keyset pages of 1000, with the header `row,outcome,action,recordId,errorCodes,errorColumns` (`;`-joined), the same per-reader view. Every cell that starts with `=`, `+`, `-`, `@`, a tab or a carriage return is prefixed with `'` and every cell is quoted per RFC 4180 (OWASP CSV injection). An `Accept` that admits neither is `406` (review S11). | yes | R9. JSON:API 1.1 governs its own media type; a CSV representation of the same list, chosen by `Accept`, is a file, as the shell's static files are (rule 2). A default `*/*` gets JSON:API. No value from the file is in the CSV: only row numbers, outcomes, ids, codes and column names (which C8 limits to field names and `id`). |
| C13 | **Every limit is a setting** (`metadata/system/platform/setting-definitions.json`, namespace `bulk`; marked `at-most-inherited`, a tenant or tier value may only lower the inherited one): `bulk.max-rows` (platform, tier, tenant; at-most-inherited; 1–100000; default 10000), `bulk.max-columns` (platform, tier, tenant; at-most-inherited; 1–1000; default 200), `bulk.max-file-bytes` (platform, tier, tenant; at-most-inherited; 1–52428800; default 10485760, 10 MiB), `bulk.max-active-jobs` (platform, tier, tenant; at-most-inherited; 1–20; default 2), `bulk.max-active-jobs-per-user` (platform, tier, tenant; at-most-inherited; 1–20; default 2), `bulk.rows-per-second` (platform, tier, tenant; at-most-inherited; 1–1000; default 100), `bulk.batch-size` (platform, tier, tenant; at-most-inherited; 1–1000; default 200, today's default, `BOC:41`), `bulk.batch-max-seconds` (platform only; 1–60; default 10), `bulk.batch-timeout-seconds` (platform only; 5–300; default 60), `bulk.batch-retry.max-attempts` (platform only; 1–20; default 5), `bulk.batch-retry.backoff-seconds` (platform only; 1–300; default 5), `bulk.cancel-lock-timeout-ms` (platform only; 100–60000; default 15000), `bulk.max-concurrent-creates` (platform only; 1–64; default 2, per process), `bulk.xlsx.max-uncompressed-bytes` (platform only; 1048576–524288000; default 104857600), `bulk.xlsx.max-entries` (platform only; 10–100000; default 10000). All read live, per request or per batch (rule 3 holds: no registry). | yes | Rule 1: two tenants may want different limits, and an operator moves them without a deploy. Today's limits are constants (`BOC:40-42`), and `batchSize` was the caller's choice: here a tenant may only lower it, since it is a database-load knob. |
| C14 | **Cancel is a `PATCH` of `status`; delete purges a final job.** `PATCH /{slug}/api/bulk-jobs/{id}` with `{status: "CANCELLED"}` on a `QUEUED` or `RUNNING` job: in one `TenantTx` that waits for the job's row lock at most `bulk.cancel-lock-timeout-ms` (a running batch holds it for at most `bulk.batch-max-seconds`, C9), the job becomes `CANCELLED` with `cancelledAt`, `cancelledBy` and `finishedAt`, its `bulk_job_row` rows are deleted, and the audit event is written; `200` with the job. Past the lock timeout, `503 DATABASE_BUSY` with `Retry-After: 1`, and nothing changed. The next queue job finds it final and does nothing. Rows already committed stay written. A final job is `409 BULK_JOB_FINAL`. Any other status value is `400 enum`. Owner scope decides who may (the owner, or `MODIFY_ALL_DATA` with read of the collection). `DELETE` of a final job (review S9): in one short `TenantTx` the job is marked `purging` (a server-only flag: from then on every read answers `404`) and a queue job `core.records.bulk.purge` is enqueued, which deletes its results in batches of `retention.batch-size` (spec p3/04 C4), each in its own transaction, then the job row; `204`. Of a `QUEUED` or `RUNNING` job, `409 BULK_JOB_ACTIVE`. `record_version.bulk_job_id` has no foreign key, like the `*By` lookups, so history keeps naming a purged job (review N7). | yes | R10, the flow-runs pattern (cancel is `PATCH status`, spec p3/03). Today's `/abort` is an action route; `422` becomes `409`, the conflict it is. The bounded lock wait makes "cancel" mean "no further row" without outliving a request. |

### Retention, audit and pages

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C15 | **`core.bulk-jobs.retention`**, a retention job type of spec p3/04 (C1, C3, C4): its first step ends orphaned jobs (C11: `QUEUED` or `RUNNING` with no live queue job for longer than twice `bulk.batch-timeout-seconds` becomes `FAILED` `ABANDONED`, its rows deleted; this step runs armed or not, since it deletes nothing a user made); then it deletes final jobs whose `finishedAt` is older than `bulk.retention.max-age-days` (platform, tier, tenant; 1–3650; default 90) with their results, in p3/04 C4's bounded batches (`retention.batch-size` rows per transaction, results counted, at most `retention.max-batches` per run), dry-run while `bulk.retention.dry-run` holds (default `true`; the scopes p3/04 C16 gives the other dry-run settings), with p3/04's output shape. Seeded as an active `scheduled-jobs` row in every tenant (provenance `core`, daily at 03:57 UTC (03:53 is taken), `parameters: {}`). | yes | Every log has its retention type (p3/04). Today's results are kept forever. |
| C16 | **Audit events** in kn-protocol's catalog (`schemas/events/event-types.v1.yaml`, producers `["kn-core"]`), through core's outbox in the transaction of the change: `bulk-job.created` (details `{collection, operation, format, rowsTotal, fileBytes}`), `bulk-job.cancelled`, `bulk-job.finished` (details `{status, errorCode, rowsSucceeded, rowsFailed}`). Actor the owner (`cancelled`: the cancelling user; `finished`: `system`), target `{type: bulk-job, id}`. No event carries a file name, a cell or a match value. | yes | R12, through the one audit pipeline (spec p2/11) instead of a log line. |
| C17 | **The pages are seeded views** (admin UI is metadata, README → Definition of done): an app-area `ui-routes` row `core.bulk-jobs` (`/{slug}/bulk-jobs`, permission `BULK_RECORD_JOBS`, a menu item under Data), and the views `core.bulk-jobs.list` (the list block over `bulk-jobs`, newest first, live through the realtime socket: one job event per batch, C9), `core.bulk-jobs.detail` (the job's fields and counts, a Cancel action that sends C14's `PATCH` when the job is not final, the results list block filtered by `job` with an outcome filter, refreshed on the job's event, and a Download action that fetches C12's route through the shell's API client with `Accept: text/csv` and saves the answer as a file: a plain link would send neither the token nor that `Accept`) and `core.bulk-jobs.new` (the record form of `bulk-jobs` with `operation`, `collection` (a picker of user collections), `matchField` (a picker of the collection's unique fields, hidden for `insert`), `delimiter` (shown for CSV) and `file` through C18's component). An admin may change any of them in the builder and reset them (spec p2/41). | yes | Today's page is hard-coded React (`UI/pages/BulkJobsPage`). |
| C18 | **One new shell component, `kn.file-input`** (kn-shell's catalog, `registerComponent` with its descriptor): a form field that reads one chosen file in the browser and sets its bound value to `{name, mediaType, content}` (base64), with descriptor props `accept` (media types) and `maxBytes` (bound to the effective `bulk.max-file-bytes` through the settings binding of spec p2/29, refused before reading with the same message the server's `422` carries). Generic: any form that sends a small file as an attribute may place it. | yes | The form needs a file field, and no catalog component reads a file into a value today. kn-files' component (p6/04 C15) uploads to a store; this one feeds a request body. |

### Records, history and events

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C19 | **A bulk write names its job.** A new pipeline constructor `Request::bulk(actor, admissions, correlation_id, job)` (one constructor, scan-pinned beside `Request::caller` and `Request::workflow` in core-authz's `field_access/scans.rs`): every stage runs as for `Request::caller`. History rows get `changeSource: BULK` (a new value in `record_version.change_source`'s CHECK, migration) and a `bulkJob` relationship; the record event's envelope has `userId` the owner and `correlationId` the job id, and its record-change payload the new optional member `bulkJob`. | yes | A record's timeline says "changed by bulk job J as Alice"; spec p2/30 C6's `changeSource` stays truthful (`API` would claim an HTTP request, `IMPORT` is the Phase 7 converter's). |
| C20 | **Each row is a normal record change.** Its record event is published (one per record, spec p3/07 rule 10), so record-triggered flows, module subscriptions, search and realtime see each row as any write. The chain and trigger limits of those engines apply unchanged. | yes | One event per record changed, as today. A bulk path that skipped events would desynchronize search and every subscriber. |
| C21 | **Dry run** (depends on §5 Q1; drop with its cases if Q1 is no). `dryRun: true` at create, immutable. The job runs exactly as C9 says, but every row's savepoint is rolled back after its result is taken, success or not, so nothing is written: no record, history row or record event; module hooks still run (C9). Results, counters, status and the audit events (`details.dryRun: true`) are as for a real run. A later row does not see an earlier row's write (an `upsert` of the same new key twice reports `created` twice), which the job's detail says. A dry run counts toward the active-job limits. | yes | Answers "will this file load?" before it changes anything, with the real checks. |
| C22 | **The job and its results are served per reader** (review B2), through core-api `RecordExtension` computed attributes (spec p3/05 stage B) on every answer, the CSV included. For a reader who is not the owner: `fileName` is `null`; `columns`, and result `errors` entries, leave out every field hidden from the reader on the collection; `rule` is left out unless the reader may read `validation-rules`; a result's `recordId` is `null` when the record is outside the reader's read scope (one `id IN (…)` read per page). The owner sees what they wrote. There is no file hash: a hash of a small file of known shape would let a reader confirm a hidden value by guessing. | yes | `VIEW_ALL_DATA` reaches every job (owner scope `ALL`); field security and row predicates still apply to its holder, so a job must not show them what the collection's own reads would not. |
| C23 | **What a column does, per operation** (review S4, B5). <br>**insert**: every column is written; `id` refused. <br>**update**: the match column finds the record and is never written; the other columns are written; an `immutable` column is refused at create (C8). <br>**upsert**: as update on a match, as insert otherwise; the match column is written only on insert; an `immutable` column is refused at create. <br>**delete**: the match column only. <br>**Every operation**: a reference column's id goes to `data.relationships.<field>` (the record API's linkage, spec p3/06 C1), and its error pointer `/data/relationships/<field>` becomes `/<field>`; a cascade a delete would need confirmed fails the row `CONFIRMATION_REQUIRED` (a job never confirms); a system-maintained, computed, read-only, `encrypted` or `secret` column never reaches a row (C8). | yes | One table instead of guesses. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `POST /api/bulk-jobs` with inline `records` | The same job with a JSON file: `file.mediaType` `application/json`. One create shape. | `BOC:103-157` |
| `POST /api/bulk-jobs/upload` (multipart) | C5: the file is an attribute of the one JSON:API create. | `BOC:169-226` |
| `batchSize` per job | A setting (C13): a database-load knob, not the caller's. | `BOC:236-238` |
| `externalIdField` matching on a non-unique field | `matchField` must be unique (C7). | `BOS:177-187` |
| `collectionId` by id | `collection` by its immutable API name, as flow runs and attachments name collections. | `BOC:117` |
| The `MANAGE_DATA` gate and its bypass | `BULK_RECORD_JOBS` admits the job; every row is checked as the owner (C2–C4). | `BOC:44-95` |
| `limit`/`offset` and `totalCount` on results | JSON:API `page` and `links` (C12). | `BOC:341-384` |
| Free-text `errorMessage` per row | Codes and pointers (C8 result shape): a message can echo a value the reader may not see. | `BOS:89-92` |
| `kelta.bulk.processor.enabled` and the 10 s poller | The queue (spec p3/01 C1); no conditional wiring (rule 6). | `W/config/BulkJobProcessorConfig.java` |
| `POST /api/collections/{name}/import/csv` | Merged: an `insert` job from a CSV file (`README.md` → Cut or merged). | `CIS`; 0 requests |
| `#` section lines in CSV (multi-collection export files) | One file, one collection; the export that wrote them is not ported. | `CIS:221` |
| Data export (`dataops.data-export`) | `later` (0 requests, 0 exports). Seam: an `export` operation of this collection whose source is a filter and whose output is a file the job holds. | inventory |
| Mass edit (`dataops.mass-edit`) | `later` (no usage signal). Seam: an `update` job whose rows come from a list view's selection or filter and one set of values instead of a file; the row path (C3) is the same. | inventory |
| The original cells in the results | Results hold row numbers, so the user finds the row in their own file; storing cells would keep data past the job and show values field security may hide from a later reader (`VIEW_ALL_DATA` holders read every job). | — |

## 5. Open questions

For Craig: product calls only. Everything else above is a design call.

- **Q1. A dry run?** A `dryRun: true` job would run every row exactly as C3 does, in a savepoint
  it always rolls back, and report each row's result without writing anything (no record, no
  event). Today has none. It costs one attribute and one branch, and it answers "will this file
  load?" before it changes ten thousand records. *Recommendation:* yes, in this slice.
- **Q2. Excel files in this slice?** ROADMAP lists `.xlsx` beside CSV in bulk import for Phase 6,
  but no tenant due to move uses bulk jobs. Reading `.xlsx` is one library (`calamine`) and C8's
  cell rules, plus a zip-bomb cap. *Recommendation:* yes, the first worksheet only; CSV alone is
  the fallback if you would rather keep the slice smaller.
- **Q3. Who may run bulk jobs by default?** C4 grants `BULK_RECORD_JOBS` to the seeded System
  Administrator profile only; an admin grants it to other profiles. Because every row is checked
  as the user, granting it widely would expose no data, but it lets one request change many
  records. *Recommendation:* administrators only by default.

## 6. Test map

### Black-box (`acceptance/automation/tests/bulk-jobs.spec.ts`, `forSlice('p6/09')`)

The cases that act between batches lower tenant A's `bulk.batch-size` to 5 and
`bulk.rows-per-second` to 1 for their own duration (C13: both tenant-settable, at most the
inherited value). A grant or revoke waits until the member's own read of `bulk-jobs` answers as
it should, since a grant reaches authorization through the broadcast.

| Rule | Test |
|---|---|
| R1, R5, C9 | `bulk-jobs.spec.ts › a CSV insert job completes and counts its rows` |
| R2, C8 | `bulk-jobs.spec.ts › a JSON upsert job updates matches and inserts the rest` |
| R2, C8 (Q2) | `bulk-jobs.spec.ts › an xlsx insert job reads the first sheet` |
| R7 | `bulk-jobs.spec.ts › a delete job deletes by id and fails a missing id` |
| R6 | `bulk-jobs.spec.ts › a failed row does not stop the job and names its codes, not its values` |
| C7 | `bulk-jobs.spec.ts › a non-unique match field is refused` |
| C7 | `bulk-jobs.spec.ts › upsert by id never creates a chosen id` |
| C8 | `bulk-jobs.spec.ts › empty cells leave fields unchanged and JSON null clears them` |
| C8 | `bulk-jobs.spec.ts › a semicolon delimiter is read` |
| R3, C8 | `bulk-jobs.spec.ts › an unparsable file is refused at create with its row` |
| R3, C8 | `bulk-jobs.spec.ts › an empty file is refused` |
| R4, C13 | `bulk-jobs.spec.ts › more rows than bulk.max-rows is refused` |
| C5, C13 | `bulk-jobs.spec.ts › a file over bulk.max-file-bytes is refused` |
| C5 | `bulk-jobs.spec.ts › content that is not base64 is refused` |
| C8 | `bulk-jobs.spec.ts › a column naming a hidden field is refused as unknown` |
| C8 | `bulk-jobs.spec.ts › an id column on insert is refused` |
| C6 | `bulk-jobs.spec.ts › a system collection is refused` |
| C6 | `bulk-jobs.spec.ts › an unknown collection is refused as a reference` |
| C6, C3 | `bulk-jobs.spec.ts › a member without the delete grant cannot create a delete job` |
| C4 | `bulk-jobs.spec.ts › a member without BULK_RECORD_JOBS cannot create or list jobs` |
| C2, C3 | `bulk-jobs.spec.ts › rows are written as the owner: field security fails a row` |
| C3 | `bulk-jobs.spec.ts › validation rules apply to every row` |
| C8, C23 | `bulk-jobs.spec.ts › a system-maintained column is refused as not writable` |
| C2 | `bulk-jobs.spec.ts › removing the owner's permission fails the job at its next batch` |
| C6, C13 | `bulk-jobs.spec.ts › a third active job is refused with BULK_JOB_LIMIT` |
| R10, C14 | `bulk-jobs.spec.ts › cancel stops the job between batches and keeps written rows` |
| C14 | `bulk-jobs.spec.ts › a final job cannot be cancelled` |
| C14 | `bulk-jobs.spec.ts › only a final job can be deleted, with its results` |
| R9, C12 | `bulk-jobs.spec.ts › results page by row and filter by outcome` |
| R9, C12 | `bulk-jobs.spec.ts › results download as CSV with formula cells neutralized` |
| C12 | `bulk-jobs.spec.ts › the results answer JSON:API to */* and 406 to an Accept of neither` |
| C19 | `bulk-jobs.spec.ts › a bulk write is history source BULK naming the job` |
| R11 | `bulk-jobs.spec.ts › another tenant's jobs and results are invisible` |
| C17 | `bulk-jobs.spec.ts › the bulk jobs page and its views are seeded` |
| C15 | `bulk-jobs.spec.ts › every tenant has the bulk-jobs retention job, active and dry-run` |
| Q1, C21 | `bulk-jobs.spec.ts › a dry run reports every row and writes nothing` |

### Internal (unit and integration tests)

| Rule | Test | Where |
|---|---|---|
| C8 | `bulk_jobs::parse::tests::csv_vectors` (RFC 4180 quoting, embedded line breaks, BOM, `\r\n`, every delimiter, a short record, invalid UTF-8), `…::json_vectors` (non-array, nested object, number forms), `…::xlsx_vectors` (dates, formulas' cached values, error cells, trailing empty rows) | kn-core |
| C8 | `bulk_jobs::parse::tests::xlsx_bomb_is_refused_while_inflating` (an entry whose header declares a small size and inflates past the cap; the total over the cap across entries; more entries than `bulk.xlsx.max-entries`; a shared-strings table past the cap) | kn-core |
| C8 | `bulk_parse_allocation::xlsx_far_corner_is_refused_before_allocating` (one cell at `XFD1048576`: refused with a bounded allocation, measured by a counting allocator), `bulk_jobs::parse::tests::xlsx_positions_past_the_limits_are_refused` (one cell past `bulk.max-columns`, one past `bulk.max-rows`) | kn-core |
| C8 | `kn_core::authz_it::bulk_jobs::protected_columns_are_refused` (`encrypted` and `secret` fields: `bulkColumnProtected`, no `bulk_job_row` written) | kn-core |
| C5, C8 | `bulk_jobs::parse::tests::json_is_streamed` (a 10 MiB array parsed with peak memory under a bound; a non-array top level refused at its first byte) | kn-core |
| C8 | `core_catalogs::field_types::tests::from_text_vectors` (every storage type's accepted and refused text) | kn-core |
| C8, C23 | `kn_core::authz_it::bulk_jobs::columns_are_checked_against_what_the_caller_may_write` (hidden and unknown answer alike `bulkColumnUnknown`; read-only by field security, system-maintained, computed and, on update or upsert, `immutable` answer `bulkColumnNotWritable`; per operation as C23's table) | kn-core |
| C2 | `core_authz::run_identity::only_the_record_tools_and_bulk_jobs_build_it` (source scan, amended) | kn-core |
| C2 | `kn_core::authz_it::bulk_jobs::the_owner_is_checked_at_every_batch` (deactivated, `API_ACCESS` removed, `BULK_RECORD_JOBS` removed, tenant suspended: `FAILED ACTOR_UNAVAILABLE`, no row of that batch written) | kn-core |
| C2, C4 | `kn_core::authz_it::bulk_jobs::a_delegated_caller_cannot_create_a_job` | kn-core |
| C4 | `core_model::package::tests::agent_tiers_match_the_write_permission` (no collection is agent `write: direct` on a write permission no delegation grants; `bulk-jobs` is `never` `refused`) | kn-core |
| C2 | `kn_core::authz_it::bulk_jobs::a_revoked_credential_fails_the_job` (the creating PAT revoked; the creating app suspended; a PAT that only expired does not stop it; a browser-session job records no credential) | kn-core |
| C3 | `kn_core::authz_it::bulk_jobs::origin_bulk_requires_api_access_and_borrows` (a collection `Gate::borrows` refuses fails every row; `flowAccess` not consulted) | kn-core |
| C3 | `kn_core::authz_it::bulk_jobs::route_and_bulk_row_answer_alike` (one table of rows: the record route's status and code and the row's result codes agree for every stage: field admission, owner scope, rule, quota, unique, module validator) | kn-core |
| C3 | `kn_core::authz_it::bulk_jobs::a_batch_holds_one_connection` (a batch on a pool of one) | kn-core |
| C7 | `kn_core::authz_it::bulk_jobs::a_match_outside_the_read_scope_is_not_found`, `…::an_upsert_onto_a_hidden_match_is_unique_violation` | kn-core |
| C7 | `kn_core::records_it::bulk_jobs::two_matches_fail_the_row_ambiguous` (the field's uniqueness dropped mid-job) | kn-core |
| C6 | `kn_core::records_it::bulk_jobs::concurrent_creates_respect_the_active_limit` (two creates racing for the last slot: one `201`, one `409`), `kn_core::authz_it::bulk_jobs::the_parse_holds_no_connection` (a create on a pool of one while a large file parses), `…::creates_over_the_per_process_cap_are_busy` (`503 BULK_BUSY`, `Retry-After`) | kn-core |
| C9 | `kn_core::authz_it::bulk_jobs::a_crash_before_commit_reapplies_nothing_twice` (the batch transaction killed after its writes; the re-claimed job writes each row once, one result each) | kn-core |
| C9 | `kn_core::records_it::bulk_jobs::rows_are_deleted_when_the_job_is_final` (completed, cancelled, failed, abandoned) | kn-core |
| C9 | `kn_core::records_it::bulk_jobs::a_stale_queue_job_does_nothing` (a queue job whose `cursor` is behind the job's), `…::the_queue_job_completes_with_the_batch` (no completed batch leaves a live queue job), `…::a_renamed_collection_fails_the_job_collection_gone` | kn-core |
| C9 | `kn_core::records_it::bulk_jobs::a_batch_stops_at_batch_max_seconds` | kn-core |
| C9 | `kn_core::tests::bulk_tables_are_tenant_scoped` (`bulk_job`, `bulk_job_row`, `bulk_job_result`: `tenant_id`, policy, RLS enabled and forced; the migration-wide check of spec p1/07) | kn-core |
| C10 | `bulk_jobs::pace::tests::next_run_at_holds_the_rate` | kn-core |
| C11 | `kn_core::authz_it::bulk_jobs::a_batch_past_its_timeout_rolls_back_and_retries`, `…::the_last_failed_attempt_fails_the_job_timeout` | kn-core |
| C11 | `kn_core::authz_it::bulk_jobs::a_busy_row_retries_the_batch`, `…::exhausted_retries_fail_the_job_exhausted`, `…::a_dead_queue_job_is_ended_by_retention` | kn-core |
| C12 | `bulk_jobs::results::tests::csv_cells_are_quoted_and_neutralized`, `…::accept_negotiation` (none, `*/*`, `application/*`, the JSON:API type, `text/csv`, both, neither) | kn-core |
| C12 | `kn_core::authz_it::bulk_jobs::results_are_403_without_the_permission_and_404_outside_scope` | kn-core |
| C5, C12 | `wiring::tests::route_table_snapshot` (amended: the results route; the create's derived body cap) and kn-edge's `routes.json` snapshot (the explicit `POST` entry) | kn-core, kn-edge |
| C5 | `kn_core::settings::tests::route_body_cap_derives_from_the_file_limit` (base64 growth, `\/` escaping, the envelope margin; a body over the cap `413` before it is read) | kn-core |
| C14 | `kn_core::records_it::bulk_jobs::cancel_waits_for_the_running_batch`, `…::cancel_past_the_lock_timeout_is_busy` | kn-core |
| C14 | `kn_core::records_it::bulk_jobs::delete_purges_results_in_batches` (the job reads `404` at once; results gone after the purge; history keeps `bulkJob`) | kn-core |
| C19 | `core_authz::field_access::bulk_source_is_set_only_by_its_constructor` (source scan), `core_metadata::history::tests::bulk_rows_name_the_job`, `core_outbox::tests::record_event_names_the_bulk_job` | kn-core |
| C13 | `kn_core::tests::bulk_settings_definitions` (ranges, scopes, `at-most-inherited`; the `at-least-twice` check of the batch timeout over `bulk.batch-max-seconds`) | kn-core |
| C21 | `kn_core::records_it::bulk_jobs::a_dry_run_writes_no_record_history_or_event` | kn-core |
| C22 | `kn_core::authz_it::bulk_jobs::a_reader_who_is_not_the_owner_sees_no_hidden_value` (`fileName` null; hidden columns and error fields left out; a `recordId` outside the reader's scope null; the CSV alike) | kn-core |
| C15 | `kn_core::records_it::jobs::bulk_retention_dry_run_counts_and_deletes_nothing`, `…::deletes_only_final_jobs_older_than_max_age` | kn-core |
| C16 | `kn_core::audit::it::bulk_job_events_carry_no_file_name_or_cell` | kn-core |
| C17 | `core_model::package::tests::bulk_jobs_pages_are_seeded`; the views validate through `wiring::tests::every_seeded_record_validates_against_its_served_schema` | kn-core |
| C18 | `kn-shell` `file-input.test.ts` (reads, base64-encodes, refuses over `maxBytes` before reading) | kn-shell |
| R13 | covered by kn-jobs' claim (spec p3/01 `skip_locked_claims_each_job_once`) and C9's row lock | kn-sdk-rust |

## 7. Contracts touched

- `kn-core/metadata/system/collections/bulk-jobs.json`, `bulk-job-results.json` (new), their
  migration (`bulk_job`, `bulk_job_row`, `bulk_job_result`; `record_version.change_source` gains
  `BULK`; `record_version.bulk_job_id`), the generated `docs/system-collections.md` and kn-protocol's
  generated schemas (`schemas/metadata/…`, written by `KN_UPDATE_DOCS=1`).
- `kn-core/metadata/system/records/permissions.json` (`BULK_RECORD_JOBS`),
  `profile-system-permissions.json` (System Administrator), `job-types.json`
  (`core.bulk-jobs.retention`), `scheduled-jobs.json` (its seeded row), `ui-routes.json`,
  `ui-views.json`, `ui-menus.json`, `ui-messages` (the pages' copy).
- `kn-core/metadata/system/platform/setting-definitions.json`: the `bulk.*` settings (C13, C15).
- kn-protocol `schemas/events/event-types.v1.yaml`: `bulk-job.created`, `.cancelled`, `.finished`;
  `schemas/events/record-changed.v1` (or its current name): the optional `bulkJob` member; the
  record-version schema's `changeSource` enum gains `BULK` and the `bulkJob` relationship.
- kn-protocol `openapi/`: the static route `GET /{slug}/api/bulk-jobs/{id}/results` with its two
  representations; the `bulk-jobs` create body's input-only `file`.
- kn-core `metadata/system/routes.json`: an explicit `POST /{slug}/api/bulk-jobs` entry with
  `maxBodyBytes` and `timeouts.readMs` (C5); `settings::RouteBodyCap` gains `derive` (C5).
- `metadata/system/platform/setting-definitions.json`'s check vocabulary gains
  `x-kn-check: at-least-twice` (C11).
- kn-sdk-rust `kn-jobs`: completing a claimed job on the caller's transaction (C9), if the
  existing `Job::complete` does not already take one.
- kn-shell: the catalog component `kn.file-input` and its descriptor (C18).

### Security paths

New entries in `.github/security-paths.yaml`, added by the code PR that adds the files:

```yaml
  - path: /kn-core/crates/kn-core/src/bulk_jobs.rs
    spec: p6/09
    reason: "bulk record jobs: the create checks, the owner check at every batch and the run identity a job writes as"
  - path: /kn-core/crates/kn-core/src/bulk_jobs/
    spec: p6/09
    reason: "bulk record jobs: the file parsers, the batch runner that writes records as the owner, the results answer"
  - path: /kn-core/crates/core-api/src/records.rs
    spec: p6/09
    reason: "the record entry every write path shares: Origin::Bulk and its admissions (review S6)"
```

Already listed and touched: core-authz whole (the run identity's scan pin, C2;
`core-authz/src/actor.rs` builds the owner's identity), and
`kn-core/crates/core-metadata/src/pipeline.rs` (`Request::bulk`, C19). `kn.file-input` (C18) is
not a security path: it reads only a file the user picks and hands its bytes to a form, which sends
them through the shell's existing API client; it adds no dependency to kn-shell's listed manifests.

## 8. Docs to update

- kn-core `CLAUDE.md`: a package-map row for `bulk_jobs` (security path), and the record entry's
  `Origin::Bulk` beside the record tools'.
- kn-core `docs/query.md` → a "Bulk record jobs" section (create checks, row path, results CSV);
  `docs/errors.md`: `BULK_FILE_TOO_LARGE`, `BULK_TOO_MANY_ROWS`, `BULK_JOB_LIMIT`,
  `BULK_JOB_FINAL`, `BULK_JOB_ACTIVE`, `BULK_BUSY`, the row codes `MATCH_AMBIGUOUS`,
  `MATCH_EMPTY`, the job codes `ACTOR_UNAVAILABLE`, `CREDENTIAL_REVOKED`, `COLLECTION_GONE`,
  `TIMEOUT`, `EXHAUSTED`, `ABANDONED`, and the field codes `bulkFileInvalid`, `bulkFileEmpty`,
  `bulkColumnUnknown`, `bulkColumnNotWritable`, `bulkColumnProtected`, `bulkColumnDuplicate`,
  `bulkColumnNotAllowed`, `bulkMatchColumnMissing`,
  `bulkMatchFieldNotUnique`, `bulkMatchFieldNotAllowed`, `bulkCollectionNotAllowed`,
  `bulkDelimiterNotAllowed`.
- kn-core `docs/runbooks/jobs.md`: a stuck or failed bulk job, the settings to move, and the
  authorization fence: a running batch holds its job's row lock and the fence's shared lock for
  at most `bulk.batch-max-seconds`, so a profile or grant change waits at most that long (review S1).
- kn-core `.claude/docs/settings.md`: the `bulk.*` keys.
- `acceptance/automation/README.md`: the inventory table row for `tests/bulk-jobs.spec.ts`.
- This spec's status line, `README.md` row 09, and the inventory rows of §1.

## 9. Review dispositions

The reviewer bot's findings on this spec's PR (kelta-io/kn-dev#811, review of `d5cbeac67`), each
with its disposition. All are accepted.

| Finding | Disposition |
|---|---|
| B1. Stored rows keep `encrypted`/`secret` values in plaintext | Fixed: option (a). C8 refuses such a column at create (`bulkColumnProtected`); C9 states `bulk_job_row` is tenant-scoped with forced RLS; internal tests `protected_columns_are_refused`, `bulk_tables_are_tenant_scoped`. |
| B2. Non-owner readers see what field security and read scope hide | Fixed: C22 serves the job and its results per reader (`fileName` owner-only, hidden columns and error fields left out, `recordId` null outside scope, CSV alike); `fileSha256` dropped; `collectionRef` is a LOOKUP with `readThrough`; internal test `a_reader_who_is_not_the_owner_sees_no_hidden_value`. |
| B3. xlsx limits do not bound memory | Fixed: C8 uses calamine's streaming cell reader, caps row and column position before allocating (new `bulk.max-columns`), counts bytes actually inflated, makes the entry cap a setting; vectors for a lying zip header and a far-corner cell. |
| B4. Create has no memory or concurrency bound; the active count races | Fixed: C5 borrows `file.content`, streams JSON, caps parses per process (`bulk.max-concurrent-creates`, `503 BULK_BUSY`); C6 orders the work: checks in a read-only transaction, parse with no transaction, then one transaction that takes the tenant's bulk advisory lock and counts again. |
| B5. Three acceptance cases cannot pass | Fixed: the grant no longer sends `granted` and waits for convergence; `bulk.batch-size` is tenant-settable (at most inherited) and the between-batch cases run at batch 5, one row a second; the system-maintained column is refused at create with `bulkColumnNotWritable`. |
| S1. A batch holds tenant-wide locks for up to the timeout | Fixed: `bulk.batch-max-seconds` bounds a batch (C9), the timeout must be at least twice it (C11), cancel waits at most `bulk.cancel-lock-timeout-ms` then `503 DATABASE_BUSY` (C14); the runbook documents the fence wait. |
| S2. A second queue chain, an unnamed give-up, a never-ending job | Fixed: the queue job carries `{jobId, cursor}` and completes in the batch's transaction, a stale one does nothing (C9); `EXHAUSTED` added; a dead queue job's bulk job is ended `ABANDONED` by the retention type's first step (C11, C15); module hooks stated at-least-once. |
| S3. A definition change mid-job | Fixed: each batch compares the collection id (`COLLECTION_GONE`); two matches fail the row `MATCH_AMBIGUOUS` (C7, C9). |
| S4. Column meaning per operation | Fixed: C23's per-operation table; C8 names `bulkColumnNotWritable`. |
| S5. Revoking the creating credential does not stop the job | Fixed: the job records the creating PAT or app and each batch checks it (`CREDENTIAL_REVOKED`, C2); expiry alone does not stop it. |
| S6. Security-path coverage and the record-entry origin | Fixed: `core-api/src/records.rs` added to §7's entries; `actor.rs` named; `Origin::Bulk` requires `API_ACCESS`, skips `flowAccess`, admits only what `Gate::borrows` admits (C3). |
| S7. Writers and events of job and result rows | Fixed earlier in this PR: `PlatformWriter::BULK_JOBS` writes the job's maintained fields once per batch with one record event; results are written by the store with no pipeline, history or event. |
| S8. Body cap and edge route do not fit the code | Fixed: `RouteBodyCap` gains a `derive` function with margin for `\/` escaping; an explicit `routes.json` `POST` entry with `maxBodyBytes` and `readMs` (C5); snapshot tests in §6. |
| S9. Retention and delete break p3/04's bounds | Fixed: retention uses p3/04 C4's bounded batches counting results and p3/04 C16's dry-run scopes (C15); `DELETE` marks the job purging and enqueues a batched purge (C14). |
| S10. `dryRun` has a test but no contract | Fixed: `dryRun` attribute and C21, both marked as depending on Q1. |
| S11. Content negotiation | Fixed: no `Accept`, `*/*` and `application/*` get JSON:API, `406` only when neither type is acceptable (C12); the download is a fetch by the shell's API client saved as a file (C17). |
| N1 | Renamed: *an xlsx insert job reads the first sheet*. |
| N2 | Fixed: `grantBulkToMembers` and `revokeGrant` poll the member's read of `bulk-jobs`. |
| N3 | Fixed: README row 09 names the queue kind `core.records.bulk`. |
| N4 | Fixed: C7 states the upsert `UNIQUE_VIOLATION` answer and that it tells no more than a `POST`. |
| N5 | Fixed: C7 orders unknown or hidden before not unique. |
| N6 | Fixed: `bulk.xlsx.max-entries`, `bulk.batch-retry.*` and `bulk.max-active-jobs-per-user` are settings (C13). |
| N7 | Fixed: `record_version.bulk_job_id` has no foreign key (C14). |
| N8 | Fixed: `403` without the permission, `404` outside owner scope (C12). |
| N9 | Fixed: C2 says rights apply per row. |
| N10 | Fixed: the case keeps the slow settings in force across the revoke and waits for the first batch. |
| N11 | Fixed: the route-table snapshot is in §6's internal table. |
| N12 | Fixed: C6 says create needs read on the collection, and why. |
| N13 | Fixed by C22: `fileName` is served to the owner only. |

## 10. Build notes (implementer, 2026-11-23)

What the build decided where this spec left a question open or did not fit the code. Each line
is the rule as built; the clauses above that it changes keep their text for the review history.

- **History column.** `data_record_version.bulk_job_id` and its `BULK` source: the record
  version table is `data_record_version`, not `record_version` (C19, §7).
- **JSON streaming.** A JSON file is read row by row through a `serde::de::SeqAccess` visitor
  over the top-level array, not `StreamDeserializer` (which reads a sequence of top-level values,
  not an array's elements); each element is parsed as a `Value` and dropped after its row (C5, C8).
- **`at-least-twice`** is a check of the object form (`{"check": "at-least-twice", "of": …}`) of
  `x-kn-check`; its test is in `core_settings::seed` (C11, C13).
- **Text conversion.** `from_text`'s vectors are `core_catalogs::storage::tests` (C8).
- **Delete.** A delete of a final job removes its results by `ON DELETE CASCADE` in the delete's
  own transaction (at most `bulk.max-rows` result rows): there is no `purging` state and no
  batched purge (C14; the test is `authz_it::bulk_jobs::cancel_ends_the_job_and_a_final_job_may_be_deleted`).
- **Retention.** The sweep counts jobs (`matched`, `deleted`), each delete taking its results by
  the cascade. The orphan step's count is a log line, not an output member: the output keeps
  p3/04 C3's shape exactly (C15).
- **Cron.** The seeded row runs daily at 03:57 UTC; 03:53 was taken (C15).
- **Results CSV.** Streamed (C12, closed 2026-12-06; was built in memory). The first page of
  the generic list is read before the answer starts, so a refusal is still the answer's status;
  then each page is sent as it is read, one page in memory at a time. The next page is the list's
  `links.next`: the list caps `page[size]` below the 1000 asked, and the in-memory build, which
  stopped at the first page shorter than 1000, served only the first 200 results. A later page
  that fails cuts the answer off (an error on the body stream), never a clean short file. Test:
  `authz_it::bulk_jobs::the_results_csv_streams_page_by_page` (2001 results, no
  `Content-Length`).
- **Parse slot.** The `bulk.max-concurrent-creates` slot is taken before the body is read; the
  body is read whole (the derived cap bounds it) and `file.content` borrowed from it (C5).
- **Per-reader attributes.** `fileName`, `columns`, `recordId` and `errors` are computed
  attributes (core-api `RecordExtension`), not stored fields of the served schema, so realtime
  events and record history never carry them (C22).
- **Credential** (C2, closed 2026-12-06). The create route is tagged `credential-source` in
  `kn-core/metadata/system/routes.json`: on such a route the edge signs a PAT's `cexp` and `cpid`
  (as on an acting module route) and, for a connected app's user token (`amr` `app`), the new
  claim `capp`, the app's client id (kn-protocol `kn-assertion.v1`; kn-service
  `Assertion::app`, checked `amr` `app` and a printable client id). Data, not code: another route
  that must know its creating credential takes the tag. The job stores `{kind: "pat", id}` or
  `{kind: "app", id: <clientId>}`, `null` for a session; a PAT or app caller whose assertion
  names no credential is refused `401` rather than stored unchecked. Each batch, after the
  owner's check, reads the store itself, not the revocation markers: the PAT's row exists and
  `revoked_at` is null (a row swept by retention counts as revoked; `expires_at` is not read, so
  an expiry does not stop the job), the app's `connected_app` row exists and is `active`.
  Otherwise `FAILED` `CREDENTIAL_REVOKED`. Tests: kn-edge
  `assertion::tests::{an_app_signs_capp, a_credential_source_route_names_the_creating_credential}`,
  kn-service `assertion::tests::capp_needs_app`, kn-core `bulk_jobs::create::tests::credentials_by_method`
  and `authz_it::bulk_jobs::a_revoked_credential_fails_the_job`.
- **Batch timeout** (C11, 2026-12-06). kn-jobs gives up on a job at its first timeout (spec p3/01
  C11), so the queue's own timeout cannot retry a timed-out batch. The batch handler enforces
  `bulk.batch-timeout-seconds` itself (`tokio::time::timeout` around the attempt; dropping it
  drops the `TenantTx`, which rolls the batch back) and answers `Retry("BATCH_TIMED_OUT")`, so a
  timed-out batch counts an attempt like a busy one; the give-up maps that error on the last
  attempt to `TIMEOUT`, any other to `EXHAUSTED`. The queue's timeout is the batch timeout plus
  `BATCH_TIMEOUT_GRACE` (5 s), a backstop only.
- **Routed input-only values.** core-api's record entry keeps an `InputOnly` handed over by a
  route (`RecordsState::with_input_only`) when the body itself carried none (C5).
- **Body cap test.** `settings::it::route_body_cap_derives_from_the_file_limit`; the `33/32`
  margin covers `\/` escaping of arbitrary bytes (base64 holds `/` once in 64), not a file whose
  base64 is all `/` (C5).
- **Tests.** The integration tests are `kn_core::authz_it::bulk_jobs` on the served process
  (its job workers run the batches): `an_insert_runs_every_row_and_records_each_result`,
  `update_and_delete_find_their_record_by_the_match_field`, `a_dry_run_writes_no_record`,
  `columns_are_checked_against_what_the_caller_may_write`, `the_create_shape_is_checked`,
  `results_are_403_without_the_permission_and_404_outside_scope`,
  `cancel_ends_the_job_and_a_final_job_may_be_deleted`, `the_active_limit_holds`,
  `the_owner_is_checked_at_every_batch`, `a_reader_who_is_not_the_owner_sees_no_file_name`,
  `a_dead_queue_job_is_ended_by_retention`. Added 2026-12-06 in the same module (the served
  process, not `records_it`): `a_crash_before_commit_reapplies_nothing_twice` (the batch's backend
  terminated while it waits, after its first row's write, to insert that row's result),
  `a_busy_row_retries_the_batch` and `exhausted_retries_fail_the_job_exhausted` (a deadlock with a
  test connection makes a row's write `40P01`, `DATABASE_BUSY`), `a_batch_past_its_timeout_rolls_back_and_retries`
  and `the_last_failed_attempt_fails_the_job_timeout` (a held row lock past a 5 s timeout),
  `a_batch_holds_one_connection` and `the_parse_holds_no_connection` (pools of one; the second
  fails when the parse holds a transaction), `a_revoked_credential_fails_the_job`,
  `the_results_csv_streams_page_by_page` and `the_definition_serves_file_as_a_write_only_input`.
  §6's other `records_it` rows stay unbuilt; the black-box suite covers their observable rules.
- **Pages** (C17, closed 2026-12-06). Cancel and Download are two shell record actions,
  `core.bulk-jobs.cancel` and `core.bulk-jobs.download`, named in the `actions` of
  `core.bulk-jobs.detail`, after the approvals precedent: web-only descriptors of placement
  `record-action` (`renderers: ["web"]`), copy in seeded `ui-messages` of area `app`, dialogs in a
  lazy chunk. Cancel shows while `status` is not final, asks first, then sends one
  `PATCH /api/bulk-jobs/{id}` with `{status: "CANCELLED"}` only; `409 BULK_JOB_FINAL` reads
  "This job has already ended." and reloads the record. Download shows once the job left
  `QUEUED`, sends one `GET …/results` with `Accept: text/csv` through the API client's `download`
  and saves it through the host's `Files.save` under the `Content-Disposition` name, else
  `bulk-job-<id>-results.csv`; a failure shows the error with Retry. Not a generic action: "final"
  is a fact of bulk jobs the catalog does not carry, the CSV route is bulk jobs' own, and route
  actions take no parameters. Tests: kn-shell `bulkJobs/actions.test.tsx`.
- **The served `file` input** (C5, C18, closed 2026-12-06). A record extension declares the
  write-only create inputs it reads (`RecordExtension::served_inputs`, empty by default; core-api
  `RecordsState::served_inputs`); core-authz's served definition adds each before the caller's
  projection (`collection_schema::serve_inputs`): a `fields` entry of type `JSON` with
  `writeOnly: true` and a `writeOnly` property in kn-protocol's property dialect (a `JSON`
  field's: `title`, `description`, `x-kn-order` after every served property, `x-kn-field-type`
  `JSON`, no `type`, so the definition stays a `collection-type-schema.v1`), never in
  `schema.required` (no stored record holds it), `schemaHash` computed again; a served field of
  the same name wins. `JobsExtension` declares `file`; its shape (`{name, mediaType, content}`)
  is the create route's check (C5). kn-ui-core counts
  `kn.file-input` as a form control (its model is the form's control for `field`, its `change` the
  form's), so the form holds, checks and sends the value like any other. Tests:
  `core_metadata::collection_schema::tests::{inputs_are_served_write_only,
  no_inputs_and_a_named_field_change_nothing, a_projected_view_keeps_the_input}`,
  `bulk_jobs::extension::tests::jobs_serve_file_as_a_write_only_input`,
  `authz_it::bulk_jobs::the_definition_serves_file_as_a_write_only_input`,
  `kn_ui_core::models::record_form::tests::a_file_input_is_its_forms_control`, kn-shell
  `file-input.test.tsx`.
