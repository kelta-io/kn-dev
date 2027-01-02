# P10.06 — Calculation runs: deterministic fan-out over a set of subjects, versioned and replayable

> **To be removed** (Craig, 2027-01-01): [p8/46](../p8/46-remove-calculation-runs-and-snapshots.md) says how. Build nothing more from this file.
> **Status:** 🟡 Mostly built (2026-12-16): the run engine, collections, routes, VERIFY, purge, retention, quota, the flow tools and durable waiting, the wasm and pure-action engines, the module-host checks, the guest SDK, R4 and R5 are built; snapshot reuse and retained WASM engine versions now have black-box coverage (2026-12-17). Tenant-defined review stages can hold close until approval. Calculation stage changes publish record events in their write transactions. Originally ⚪ Draft (2026-12-15). Security slice: it adds a platform writer (`PlatformWriter::CALCULATIONS`,
> `core-metadata/src/actor.rs`), a capability kind in the wasm sandbox (`core-wasm`, `kn:extension`) and a
> run that writes records as a user who is not on the request (as spec p6/09). Craig reviews the spec; the
> reviewer bot reviews it too.
> **Repos:** kn-protocol, kn-core (`core-jobs` queue kinds, a new crate `core-calculations`, `core-wasm`,
> `core-metadata`, `core-flow-runs`), kn-sdk-rust (`kn-module` calculator guest SDK), kn-shell (seeded views),
> kn-dev (acceptance, inventory) · **Extractor session:** the session that adds this file ·
> **Implementer session:** a different session (CLAUDE.md → Spec workflow).
> **Reference:** none for the feature. Today's Kelta has a job queue and flows and no run, replay or
> trace abstraction. This spec reads Kelta Next's own code at `origin/main` `2112f4cbd`: `kn-sdk-rust/crates/kn-jobs`
> (`queue.rs`, `schema.rs`, `worker.rs`), `kn-core/crates/core-jobs`, `core-flow-runs`, `core-wasm`, `core-settings/src/quota.rs`,
> `core-metadata/src/actor.rs`, `kn-protocol/wit/kn-extension`.

"Spec pN/NN" names another slice and its terms are used as defined there: p3/01 (queue, job types, scheduled
jobs), p3/03 (flow runs), p3/08 (waits), p4/04 and p4/11 (module actions, the wasm runtime), p6/09 (bulk jobs,
the precedent for a run that writes as its owner), p9/03 and p9/06 (tree scope, node context on jobs), p2/06
(quotas), p2/47 (seal rules), p2/48 (range keys). Three other p10 slices own what this one uses and does not
redefine: **p10/01** (declarative lifecycles: states, transitions as records, guards), **p10/02** (an atomic
multi-record write: `POST /api/operations` and its in-process engine, savepoints, group checks) and **p10/07**
(data snapshots: an immutable digest-checked copy of a **small** declared set of settings, config items and
records, at most 500 items and 1 MiB by default). Where one of them names a thing differently, that
spec prevails and this one is amended in the same PR.

## 1. Scope

Inventory rows: new `core.calculations.runs`, `core.calculations.kinds`, `core.calculations.replay`.

**The jobs.** A tenant has to compute one figure set per subject, for a whole population, on a date, and
trust it: an invoice per customer, a leave balance per employee, a depreciation line per asset, a tax
statement per account. The population is thousands to hundreds of thousands. The result must be the same if
computed again from the same inputs, must not change once the period is closed, must show how each figure
came about (a trace), and a correction must be a new version beside the old one. Today the pieces exist but
not the job: the queue runs jobs with leases and retries (p3/01), a flow can map over at most
`flows.map.max-items` (1000) items (p3/03 C9), bulk jobs write at most 100 000 rows from a file as the owner
(p6/09). A flow that loops over 100 000 subjects would put 100 000 step rows in the run log, share one run
state of at most 256 KiB and have no atomic, replayable result.

**What this slice makes work.**

1. **`calculation-kinds`**, a read-only catalog: what a run computes. A kind names a **pure function** (a wasm
   *calculator*, or a module action marked pure), how each subject's input document is assembled
   from the subject's records (data), what outputs the function may emit and into which collections, and the run parameters.
2. **`calculation-runs`**: a run of a kind over a set of subjects on a date. The server pins the
   configuration in a snapshot (p10/07), freezes each subject's input document, fans the subjects out as
   chunks on the queue, writes each subject's results as one atomic group (p10/02), and moves through stages. A rerun is a new **version** of the same run key.
3. **Replay**: a `VERIFY` run recomputes every subject from the pinned inputs and the recorded function, and
   compares result hashes. It writes nothing.
4. **Limits and fairness**: chunk size, parallelism, subject count, per-subject time and bytes, per-tenant
   active runs and a metered quota, all settings.
5. **A flow tool** `calculation.run`, so a flow (p3) starts a run and waits for it as for a subflow.

The function never reads the database, the clock, the network or a random source: it is handed one input
document and returns one output document. All variation (rates, calendars, rules) arrives as pinned input.

**Gate suites moved:** none. Black-box cases in `acceptance/automation/tests/calculation-runs.spec.ts`
(`forSlice('p10/06')`), run on a test stack with a deterministic calculator module (§7, test fixtures).

### Terms

| Term | Meaning |
|---|---|
| kind | A `calculation-kinds` entry (the function, its inputs and outputs, its run parameters). |
| subject | One record of the kind's subject collection that a run computes (a customer, an employee, an asset). |
| run | A `calculation-runs` row: one execution of one kind over one subject set; `key` plus `version` name it. |
| key | The business name of a run that repeats (`2026-12-close`, `q4-statements`). One key, many versions. |
| version | 1, 2, … per `(kind, key)`. A new version never edits an older one. |
| chunk | A contiguous range of ordinals of a run's subjects: the unit of one queue job and one atomic write. |
| input document | What the function receives for one subject (R9); its canonical hash is the `inputHash`. |
| result document | What it returns: `outputs` (records) and `trace` (R12); its canonical hash is the `resultHash`. |
| engine digest | The identity of the function that ran: the wasm component's SHA-256, or the action's module version. |
| replay | A `VERIFY` run (R30). |

## 2. Behavior

There is nothing to keep from the reference. The rules are new.

### The catalog and its contract

| # | Rule |
|---|---|
| R1 | **`calculation-kinds` is a catalog** (ROADMAP → Catalogs; read-only to tenants, entries from a package, as `job-types` and `flow-tools`): `key` (`^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$`), `displayName`, `description`, `owner` (`core` \| `module:<id>`), `engine` (R2), `subjectCollection` (a collection name), `params` (JSON Schema of the run's `params`), `asOfRequired` (default `true`), `inputs` (R9), `pins` (the name of a `snapshot-specs` item, p10/07 R1, optional: R11), `outputs` (R10), `permission` (a catalog permission name, default `RUN_CALCULATIONS`, R22), `timeoutSeconds`, `since`. Core entries join with their engines; a module's entries come from its package (p4/03). |
| R2 | **Two engines.** `engine: {type: "wasm", capability: "<key>"}`: a **calculator** capability of the owning module install (R3). `engine: {type: "action", tool: "<moduleId>.<key>"}`: a module action (`kind: module` flow tool, p4/04 C1) whose manifest entry says `pure: true`, called through the module host. A wasm calculator is deterministic by construction; an action is deterministic by the module's promise and is checked by sampled replay (R31). |
| R3 | **The wasm calculator.** `kn:extension` gains the capability kind `calculators` and the interface `calculator { calculate: func(input: json) -> calculation-verdict }` in a new world `calculation` that imports `log` and **nothing else**: no `records`, no clock, no randomness, no network (`kn-protocol/wit/kn-extension/`, `wit/vectors/` gain a stub and a refused-import vector as p4/11 has). A component that imports anything outside the world is refused at install (`INVALID_MANIFEST`, `meta.import`). The verdict is `ok(result-json)` or `refused(code, cause)`. The sandbox limits are p4/11 C11's settings (fuel, memory, deadline); a calculator call's deadline is `calc.subject-timeout-ms`. |
| R4 | **A kind is checked when its package installs** (the validator of the catalog entry, as `flow-tools`): `subjectCollection` and every `outputs[].collection` exist and are user collections; each output's `runField`, `subjectField` and optional `lineField` are fields of it (`x-kn-ref`, `onDelete: restrict`: they cannot be deleted while a kind names them, `409 IN_USE`); the output collection holds a **unique constraint** (p2/05) over `[runField, subjectField]` plus `lineField` when present, else `400 outputNotUnique` (this is what makes a result write idempotent, R19); `engine` names an installed capability or action. |
| R5 | **Output collections are the engine's.** A collection named by a kind's `outputs` refuses every writer but `PlatformWriter::CALCULATIONS` (`403 derivedRow`, as spec p6/10 C3's derived tool rows: `core-metadata/src/apis.rs` `DERIVED_ROW`), a plan's apply and an import included. Reads follow the collection's own grants and field security, so a result is read as any record is. Only a writer of the collection's package or the kind's owner may make a collection an output: a tenant cannot name one of its own collections as a calculation output (kinds are package data). |

### Runs, versions, stages

| # | Rule |
|---|---|
| R6 | **`calculation-runs` is a system collection** (written only as `PlatformWriter::CALCULATIONS`, read with the kind's permission). Attributes: `kind`, `key` (1–100 characters), `version` (server-assigned), `mode` (`CALCULATE` \| `VERIFY`), `asOf` (date), `params`, `subjects` (R7), `failurePolicy` (R24), `status` (R8), `snapshot` (a `LOOKUP` to `data-snapshots`: the configuration pin, p10/07 R26), `engine` (R14), counters `subjectsTotal`, `subjectsSucceeded`, `subjectsFailed`, `chunksTotal`, `chunksDone`, `resultRecords`, timestamps (`queuedAt`, `plannedAt`, `startedAt`, `calculatedAt`, `closedAt`, `finishedAt`), `errorCode`, `reason` (a required text when `version` > 1); relationships `owner` (users), `supersedes` (the previous version), `verifies` (VERIFY only). `current` is a computed attribute (R13). |
| R7 | **Subjects** are `{filter?, ids?}`: a filter in the list grammar over the kind's `subjectCollection`, or an explicit id list (at most `calc.max-explicit-subjects`, default 10 000), exactly one of them, else `400 required` at `/data/attributes/subjects`. A filter is evaluated **as the run's owner at planning time** (their read reach and field security, p9/03), so the owner cannot compute for a subject they cannot read; an id they cannot read is skipped and counted (`subjectsSkipped`, never named). The subject count past `calc.max-subjects` is `400 maxSubjects` at the pointer and nothing is written. |
| R8 | **Stages** are a lifecycle (p10/01) seeded for `calculation-runs`: `QUEUED` → `PLANNING` → `CALCULATING` → `CALCULATED` → `CLOSED`, with `FAILED` and `CANCELLED` as terminal stages. The engine owns every transition into `PLANNING`, `CALCULATING`, `CALCULATED` and `FAILED`; `close` and `cancel` are the owner's. A tenant may insert **its own stages** between `CALCULATED` and `CLOSED` (a review, an approval; a transition guard may require an approval request, p3/11, or a role) and may not remove or rename an engine stage or add a transition out of a terminal stage (`400 lifecycleEngineStage`, p10/01's guard hook). `VERIFY` runs use `QUEUED` → `PLANNING` → `CALCULATING` → `CALCULATED` and never close. |
| R9 | **The input document** of a subject is assembled by the engine **at planning** (R16) from the kind's `inputs`, a list of `{name, collection, filter, limit?, fields?}` where `filter` is a template over `{subject, params, asOf}` (`"employee": "{subject.id}"`, `"effectiveOn": "{asOf}"`) in the list grammar. The document is `{run: {key, version, asOf}, params, subject: <the subject record>, inputs: {<name>: [records]}, pinned: <the configuration pin, R11>}`. Subject data is read as the kind's owner install's service principal inside its declared `reads` (p4/11 C10: consented at install), never as the run's owner, so a result does not depend on who started the run (§5 Q3). A field a record lacks is absent, never `null`-filled. **The document is stored** in the run's `calculation_subject_input` table (R16) and every later step, a chunk, a subject retry and a `VERIFY`, reads that stored copy and never the live records. |
| R10 | **The result document** is `{outputs: {<outputKey>: [<record values>]}, trace: <value>?}`. Each `outputs` key is declared by the kind: `{key, collection, runField, subjectField, lineField?, events?, trace?}`. The engine, not the function, sets `runField` and `subjectField` (a function that sets them is `Calculation.OutputInvalid`); `lineField` is the 1-based position in the list; values are checked against the collection's fields and **its validation rules and unique constraints run** (the write pipeline's stages, as an `APPROVALS` write). An output whose collection the kind does not declare, or a value the collection refuses, fails that subject with `Calculation.OutputInvalid` and writes nothing for it. |
| R11 | **Two pins, two sizes.** The **configuration pin** is a data snapshot (p10/07): at `PLANNING` the engine captures the `snapshot-specs` item the kind names in `pins` (settings, config items and rate or decision tables as of `asOf`, p10/05; a calendar's rows, p10/20), with the run's `params` and `asOf` as the capture's parameters, **before any input is read**, and records the snapshot id on the run. It is small by p10/07's limits (`snapshots.max-items` 500, `snapshots.max-bytes` 1 MiB; a tenant with a larger rate table raises its snapshot limits, §5 Q5) and is handed to every function call as `pinned`. The capture runs as the run's owner (p10/07 R10: a snapshot reads as the caller), so an owner who cannot read a pinned item fails the run `PIN_UNREADABLE`. The **data pin** is the stored input documents (R9): per subject, so it scales with the subject count, not with p10/07's limits. A run never reads live subject data after planning. A `VERIFY` run and a new version may name `snapshotFrom: <run>` to reuse a configuration pin (R30, R13). |
| R12 | **The trace.** `trace` is any JSON value (the figure, its formula, its input values and the pinned rates it used), at most `calc.max-trace-bytes` (default 64 KiB) per subject. A kind says where it lives: `outputs[].trace: true` marks an output collection whose rows are trace rows (one per figure), written like any output, or `traceField` names a JSON field of an output collection that takes the value. The engine also keeps `inputHash`, `resultHash`, `engineDigest` and the snapshot id **on every subject row** (R16), so a figure's lineage is answerable without the trace. |
| R13 | **Versions.** `POST /api/calculation-runs` with an existing `(kind, key)` creates `version = max + 1`, under the key's advisory lock, so two concurrent creates get 2 and 3, never two 2s. It needs `reason` (`400 required` at `/data/attributes/reason` without) and answers `409 CALCULATION_RUN_ACTIVE` (with `meta.runId`) while a version of the key is `QUEUED`, `PLANNING` or `CALCULATING`. Versions are never edited: a `PATCH` of any attribute but `status` is `400 immutable`. A version's results stay as written when a newer version is made. `current` is true for the highest `CLOSED` version of a key. A `CALCULATED` version that is not closed can be superseded by a new version and is then marked `status: CANCELLED` with `reason: SUPERSEDED`; its results stay readable (labelled by their run) until purged (R27). |
| R14 | **The engine is recorded.** At start the run stores `engine` = `{type, digest, module, moduleVersion}`: the SHA-256 of the wasm component, or the action's module version. Every subject row repeats `engineDigest`. A module upgrade between runs changes the digest of the next run; it never changes a run in flight, whose chunks use the digest the run recorded (the module host keeps that component loaded, or the next chunk fails `Calculation.EngineUnavailable` and the run `FAILED`). |

### Planning, fan-out and the queue

| # | Rule |
|---|---|
| R15 | **Create is one transaction.** `POST /api/calculation-runs` answers `201` with `Location` and the run (`QUEUED`), after: the kind and its permission are checked (R22), `params` against `params` schema (`400` at `/data/attributes/params/…`), `asOf` present when required, the tenant's `calc.max-active-runs` (R26) and the quota (R28) checked, and **one** queue job `core.calculation.plan` written in the same `TenantTx` with the run (payload: run id only, spec p3/01 → `MAX_PAYLOAD_BYTES` 8 KiB). The job carries the owner's node context (p9/06 R7). |
| R16 | **Planning** (`core.calculation.plan`) captures the configuration pin (R11), resolves the subjects (R7) in id order and, in batches of `calc.plan-batch-size` each in its own short `TenantTx`, **assembles and stores each subject's input document** (R9) and writes its row into `calculation_subject` (`run`, `ordinal`, `subjectId`, `status` `PENDING`, `attempts`, `inputHash`, `resultHash`, `engineDigest`, `errorCode`, `durationMs`) and its document into `calculation_subject_input` (`run`, `ordinal`, `document` jsonb, `bytes`), at most `calc.max-input-bytes` each and `calc.max-run-input-bytes` for the run (`FAILED` `INPUT_TOO_LARGE`, nothing computed). It then sets `subjectsTotal`, `chunksTotal` = ceil(total / `calc.chunk-size`) and the stage `CALCULATING`, and enqueues the first chunk jobs (R17). Inputs are therefore **frozen before the first result exists**: the planning stage is the window in which live data can drift between subjects, and a tenant that needs one instant freezes its input collections for that stage (a lifecycle stage, p10/01). Both tables are **not record collections**: tenant- and node-scoped (RLS and `org_node_reach`, p9/03 R11), no per-row history or event; the subject table is read through `GET /api/calculation-runs/{id}/subjects` (`filter[status]`, `filter[errorCode]`, `page[size]` up to 1000, cursor links, JSON:API, the run's read permission); the input table is never served (a document may hold values the reader's field security hides; an authorized reader gets its `inputHash`, and the kind's `trace` shows what the figure used). Planning is resumable: a re-run after a crash continues after the last committed ordinal. |
| R17 | **A run keeps at most `calc.max-parallel-chunks` chunk jobs on the queue** (default 4, 1–64). It enqueues that many at the start of `CALCULATING`; each chunk job, in the transaction that finishes it, enqueues the next unstarted chunk. So 100 000 subjects at 200 per chunk are 500 chunks and never 500 queue rows, a run's own backlog cannot bury the tenant's flows, and cancel needs no queue sweep. A chunk job's payload is `{run, chunk}`; the queue kind `core.calculation.chunk` has the timeout `calc.chunk-timeout-seconds` (default 120; at least twice the chunk's expected time, a cross-setting check as p6/09 C11) and retries a transient failure (`Calculation.Busy`, `States.Timeout` of the engine, a database busy answer) `calc.chunk-max-attempts` times (default 5) with doubling backoff (p3/01 C12). |
| R18 | **A chunk** runs in this order: (1) in a `TenantTx` read the run (still `CALCULATING`, else the job ends doing nothing) and the chunk's `PENDING` subject rows with their **stored** input documents; (2) call the function **outside any transaction**, one subject at a time within the chunk, in parallel across chunks, each call within `calc.subject-timeout-ms` (default 5000) and within `calc.max-output-bytes` (1 MiB); (3) check each result against R10 and hash it; (4) commit the succeeded subjects in **sub-batches** of at most `calc.max-rows-per-commit` result rows (default 2000, so a commit stays under `atomic.max-written-rows` of p10/02 R20 and holds its locks briefly): in one `TenantTx` per sub-batch re-read the run's row under its lock (a cancel or a failed policy wins: nothing further is written), write **each subject's outputs as one atomic group** through p10/02's engine in-process (savepoint per group, group checks such as p10/04's balance run, R22 there; a group that fails fails that subject only, `Calculation.OutputInvalid`, and its savepoint rolls back), update the subject rows of the sub-batch (`SUCCEEDED` or `FAILED` with `errorCode`), the run's counters; the last sub-batch also enqueues the next chunk or, when no `PENDING` row is left and no chunk is in flight, advances the stage to `CALCULATED`. A transaction holds no lock while the function runs, so a slow function never holds a connection. A subject whose outputs exceed `atomic.max-written-rows` fails `Calculation.OutputInvalid` (`cause` `too-many-rows`). |
| R19 | **Exactly-once result writes.** A chunk job may run more than once (lease lost, a crash after a sub-batch committed but before the queue deletes the job, p3/01 C12). A subject's rows, its subject-row status and its outputs commit in one transaction, so a re-run finds those subjects no longer `PENDING` and recomputes only the others; the output collection's unique key (R4) is the structural backstop (a duplicate is refused, never written twice). p10/02's `Idempotency-Key` table is **not** used: the subject row's status, committed with the outputs, is the key. The black-box test kills a worker between commit and job deletion and counts: one result row per subject and line. |
| R20 | **Retry of a subject** inside a version: `POST /api/calculation-runs/{id}/subject-retries` (a creation resource, `201`, not stored) with `status: FAILED` or a list of `subjects` ids: sets those `FAILED` rows back to `PENDING` and enqueues chunks, only while the run is `CALCULATED`, `CALCULATING` or `FAILED` and not closed (`409 CALCULATION_RUN_CLOSED` otherwise). It re-uses the run's configuration pin, **the stored input documents** and engine digest, so a retried subject computes from exactly the inputs the first attempt had, whatever changed since. Succeeded subjects are never recomputed within a version. |
| R21 | **Cancel** is `PATCH /api/calculation-runs/{id}` with `status: CANCELLED` (any other status in the request but `CLOSED` is `400 enum`): in one transaction under the run's lock the run becomes `CANCELLED`, no further chunk is enqueued, a chunk in flight finishes but its results are discarded (R18 step 5), pending subjects stay `PENDING`. Cancelling a `CLOSED` run is `409 CALCULATION_RUN_CLOSED`; a final run is `409 CALCULATION_RUN_FINAL`. Cancel is idempotent. |

### Who, limits, failure

| # | Rule |
|---|---|
| R22 | **Who may start, and as whom.** The system permission `RUN_CALCULATIONS` (`setupGrade: false`, `delegationGrantable: false`, granted by core's package to `System Administrator` only), or the kind's own `permission`, is checked at create and again at the start of every chunk (a revoked permission stops the run: `FAILED` `OWNER_NOT_PERMITTED`). The run stores the owner's user id and **no token or assertion** (as p6/09 C2). Results are written as `PlatformWriter::CALCULATIONS` **with the owner's attribution** (`createdBy`, history `changedBy`, as `APPROVALS`, spec p3/11 C10), change source `CALCULATION`, and name the run in a `calculationRun` relation on the version row (as p6/09 C19). |
| R23 | **Node context.** A run is bound at its creator's node and assignment (p9/06). Subjects outside that node's reach are not planned. The output records are placed at the **subject record's node** when the output collection is `treeScope: node` (the placement check of p9/03 applies, the write names its node), and at the root when it is `tenant` (to confirm against p9/03's placement API). Chunk jobs carry the run's context; a chunk whose context ended fails the run `ORG_CONTEXT_ENDED` (as p3/03's step jobs, p9/06 R18). |
| R24 | **Partial failure is a policy of the run**, defaulted by the kind: `failurePolicy: {mode: "abort" \| "tolerate", maxFailed?, maxFailedPercent?}` (default `tolerate`, 0 failures: the first failed subject ends the run, since a period close must not go ahead with one subject missing). A subject fails only for a **definite** reason: a `refused` verdict (its code kept, never a value), `Calculation.OutputInvalid`, a function trap or fuel exhaustion (`Calculation.FunctionFailed`, p4/11 C6's repeatable failures, not retried), an input over its byte limit. A transient failure is the chunk's retry (R17). When failed subjects exceed the policy, the run becomes `FAILED` with `errorCode: TOO_MANY_FAILURES`, no further chunk is enqueued, and written chunks stay. |
| R25 | **Close.** `PATCH status: CLOSED` on a `CALCULATED` run (or the tenant's last stage before it, R8): `409 CALCULATION_RUN_NOT_COMPLETE` (with `meta.pending`, `meta.failed`) unless no subject is `PENDING` and `failed` is within the policy. Closing sets `closedAt`; the run's `snapshot` `LOOKUP` **holds** the configuration pin (p10/07 R21: a referenced snapshot cannot be deleted), and the stored inputs stay while the run does (R29), and makes every attribute of the run and every row of its outputs final: the engine writes no further result for a closed run, the outputs refuse other writers (R5), and a subject retry is `409 CALCULATION_RUN_CLOSED`. A correction is a new version (R13). Close is audited (R34). |
| R26 | **Limits are settings** (core's package, namespace `calc`, rule 1; `at-most-inherited`, so a tenant or tier value may only lower the inherited one): `calc.max-subjects` (platform, tier, tenant; 1–2 000 000, default 500 000), `calc.chunk-size` (1–5000, default 200), `calc.max-parallel-chunks` (1–64, 4), `calc.max-active-runs` (per tenant, 1–50, default 2: a third run stays `QUEUED` and its plan job is enqueued as one finishes, a `QUEUED` run waits at most `calc.queue-timeout-minutes`, default 1440, then `FAILED` `QUEUE_TIMEOUT`), `calc.subject-timeout-ms` (10–60000, 5000), `calc.chunk-timeout-seconds` (10–900, 120), `calc.chunk-max-attempts` (1–10, 5), `calc.max-input-bytes` (1 KiB–8 MiB, 256 KiB per subject), `calc.max-run-input-bytes` (1 MiB–64 GiB, 4 GiB per run), `calc.max-output-bytes` (1 KiB–8 MiB, 1 MiB), `calc.max-rows-per-commit` (10–5000, 2000), `calc.inputs.keep-days-after-close` (1–36 500, default `null`: keep), `calc.max-trace-bytes` (1 KiB–1 MiB, 64 KiB), `calc.plan-batch-size` (100–10 000, 2000), `calc.max-explicit-subjects` (1–100 000, 10 000), `calc.verify.sample-percent` (0–100, default 0 for wasm engines and 1 for action engines, R31). Platform-only knobs have exposure `platform`; the per-tenant ones `admin`. |
| R27 | **Fairness.** The queue gives each tenant at most `jobs.max-concurrent-per-tenant` running jobs and claims the least busy tenant first (`kn-jobs` `schema.rs` `claim_candidates`: `ORDER BY running, oldest`, p3/01 C14); a run adds R17's bound on its own queue depth and `calc.max-active-runs`. So one tenant's 500 000-subject run delays that tenant's own flows by at most the chunks it runs concurrently and never another tenant's job. |
| R28 | **A metered quota.** `quota.calculation-subjects-per-month` (a `period` quota, month, default `null`: unlimited; platform, tier and tenant; p2/06). Planning calls `QuotaMeter::consume` with the planned subject count of a `CALCULATE` run (not `VERIFY`): past the limit the run is `FAILED` `QUOTA_EXCEEDED` (`meta.quota`, `meta.limit`, `meta.used`) before any subject is computed. A cancelled run does not return its count (it spent the planning). |
| R29 | **Purge and retention.** `DELETE /api/calculation-runs/{id}` is allowed for a `CANCELLED` or `FAILED` run only (`409 CALCULATION_RUN_CLOSED` for a closed one, `409 CALCULATION_RUN_ACTIVE` for a live one): it enqueues `core.calculation.purge`, which deletes the run's output records in atomic batches (as the engine, bypassing R5 for its own rows), its subject rows and then the run; version numbers are not reused. A closed run is deleted only by retention under legal hold rules (p10/08), never by a client. The job type `core.calculations.retention` (p3/04's shape: dry-run by default, `calc.retention.max-age-days`, default null: keep) deletes final `CANCELLED`, `FAILED` and `VERIFY` runs older than the window and never a `CLOSED` run, and, when `calc.inputs.keep-days-after-close` is set, the stored input documents of a `CLOSED` run older than that (the run, its results and its trace stay; a later `VERIFY` is then `409 CALCULATION_INPUTS_PURGED`). |

### Replay and determinism

| # | Rule |
|---|---|
| R30 | **Replay is a `VERIFY` run.** `POST /api/calculation-runs` with `mode: VERIFY` and relationship `verifies` (a `CALCULATED` or `CLOSED` run): it copies the kind, `asOf`, `params` and subject list, reads the verified run's **stored input documents**, **configuration pin** and recorded **engine digest**, computes each subject, and compares the new `resultHash` with the stored one. It writes no output record, assembles no input, captures no snapshot and takes no quota. Its run has `subjectsMatched`, `subjectsDiffer`, `subjectsMissing` and, for the first `calc.verify.max-differences` (default 50) differing subjects, a row in the subject table with `errorCode: HASH_DIFFERS`. It succeeds (`CALCULATED`) when none differ, else `FAILED` `NON_DETERMINISTIC`. An unavailable engine digest is `409 CALCULATION_ENGINE_UNAVAILABLE`, and inputs removed by retention (R29) `409 CALCULATION_INPUTS_PURGED`, both at create. `VERIFY` needs `RUN_CALCULATIONS` and obeys R26's limits; it may run on a `CLOSED` run (closing forbids writes, not reads). |
| R31 | **Sampled self-check.** Every chunk of an `action` engine recomputes `calc.verify.sample-percent` of its subjects a second time in the same chunk and compares hashes; a difference fails the subject `Calculation.NonDeterministic` (never retried). A wasm engine defaults to 0 (determinism is by construction, R3) and may be raised. |
| R32 | **Canonical hashing.** `inputHash` and `resultHash` are SHA-256 of the RFC 8785 canonical JSON of the document, with object keys sorted, numbers in their shortest form and **decimals as strings** (a number the function wrote as a float is `Calculation.OutputInvalid`, so results never depend on float printing). The same document hashes the same on every pod and architecture; a shared vector file in `kn-protocol/schemas/calculations/hash-vectors.json` is run by the Rust unit test and the module SDK's test. |
| R33 | **`calculation.run` flow tool.** A `flow-tools` entry (`kind: core`, `category: calculations`): input `{kind, key, asOf?, params?, subjects, failurePolicy?, reason?}`, output `{run, version, status, subjectsTotal, subjectsSucceeded, subjectsFailed}`. It creates the run as the run's actor (p3/06 run identity; needs `RUN_CALCULATIONS`) and **waits for the run to reach `CALCULATED` as a subflow task waits for its child** (p3/08 D3), holding no worker; a `FAILED` run raises `Calculation.Failed` (`cause` has the error code), a cancelled one `Calculation.Cancelled`, both catchable. Close is a separate call: `calculation.close` (input `{run}`), so a flow can put an approval between (p3/11 `approval.submit`). A repeated step with the same call id returns the same run (idempotency key = the step's `callId`, p3/10 C3). Defaults: `timeoutSeconds` 30 to start (the wait is the run's), retry none, `idempotent: true`. |
| R34 | **Audit and events.** Audit events (spec p2/11, kn-protocol `event-types`): `calculation-run.created`, `calculation-run.closed`, `calculation-run.cancelled`, `calculation-run.failed`, `calculation-run.verified`, with the kind, key, version, counts and actor, through the outbox in the transaction of the change; the run's own changes are also record events (one per stage change, never one per subject). Output records publish a record event each unless the kind's output sets `events: false` (a large trace table), which the kind's package data decides (rule 1). |
| R35 | **Tenant isolation.** Every table of this slice is tenant-scoped and node-scoped with RLS; the chunk job reads and writes only in its tenant's `TenantTx`; one tenant never sees, cancels, verifies or counts another's runs, subjects or results. The subject table's `subjectId` is not a foreign key to the subject collection (a subject deleted later keeps its row). |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Fan-out is chunks with a bounded window (R17), not one queue job per subject and not a flow `map`.** A flow `map` keeps every item in the run state (`flows.map.max-items` 1000, state 256 KiB, a step row per item). | no | 100 000 subjects must neither flood the queue nor the run log. |
| C2 | **The function is data-in, data-out (R3, R9).** No host read, no clock, no randomness. A calculator that wants a rate gets it in `pinned`. | yes (module authors) | Purity is enforced by the sandbox, not trusted; replay can then be exact. |
| C3 | **Results are written by the engine, one atomic group per subject (R18).** A function never writes. | no | Exactly-once and the closed-run guarantee (R19, R25) have one writer to reason about. |
| C4 | **`PlatformWriter::CALCULATIONS`** and change source `CALCULATION`; `record_version.change_source`'s check gains the value (migration). | no | The p6/09 `BULK` and p3/06 `WORKFLOW` precedent; history says a run wrote this. |
| C5 | **The subject table is an internal table, not a collection (R16).** | yes (API: related link only) | History and a record event per subject row would triple the write volume. |
| C6 | **Stages are a p10/01 lifecycle with engine-owned stages (R8).** | yes | A tenant's review step is data; the engine's steps cannot be removed. |
| C7 | **Settings and one quota (R26, R28)**; nothing is a code constant a tenant could want different. | yes | Rule 1. |
| C8 | **Inputs are frozen and stored per subject at planning (R9, R16).** Nothing in a run reads live subject data after planning, and a retry or a replay reads the stored copy. | no | Replay and retry must not depend on what changed since; p10/07's snapshot is too small to carry per-subject data. |
| C9 | **New refusal codes** in `errors.yaml`: `CALCULATION_RUN_ACTIVE`, `CALCULATION_RUN_CLOSED`, `CALCULATION_RUN_FINAL`, `CALCULATION_RUN_NOT_COMPLETE`, `CALCULATION_ENGINE_UNAVAILABLE` (409); constraints `maxSubjects`, `outputNotUnique`, `lifecycleEngineStage`; error names `Calculation.Failed`, `Calculation.Cancelled`, `Calculation.OutputInvalid`, `Calculation.FunctionFailed`, `Calculation.NonDeterministic`, `Calculation.EngineUnavailable`, `Calculation.Busy`. | yes | One code per refusal a client acts on. |

## 4. Not ported

Nothing. Today's Kelta has no run abstraction. **Out of scope** (and where it goes):

| What | Where |
|---|---|
| Authoring a calculator as tenant code (a script, a wasm upload by a tenant) | `later`: tenant-authored wasm and scripts are `later` (spec p4/11, p3 Decisions); a calculator today comes with a module package. |
| A rate table, a decision table, a ledger entry | p10/05 (rates and decision tables are pinned through R11), p10/04 (a kind's output may be ledger entries once p10/04 lands: it is an ordinary output collection written by the engine). |
| Notification of a finished run | A flow on the `calculation-runs` record event (p3/07) or the alerting watches (p6/01). |
| Per-subject streaming of progress to the browser | The run's counters change once per chunk and reach the UI through the realtime socket as record events (one per chunk). |

## 5. Open questions

For Craig. Each has my recommendation.

1. **Engines in v1.** Wasm calculators only (determinism by construction), or also pure module actions
   (R2: a Rust or TypeScript module running out of process, checked by sampled replay)? *Recommend both,
   wasm first in the build order*: the kind's `engine` is data, and a module that cannot be compiled to a
   component today still has a path; the sampled check (R31) and `VERIFY` (R30) catch a lie.
2. **May a closed version be superseded?** R13 allows a new version of a closed key (with a `reason`), and
   the old one stays `CLOSED`; `current` moves to the newer once it closes. *Recommend yes*: a correction is
   a new version beside the old, never an edit, which is the guarantee wanted. A tenant that wants "no
   rerun after close" adds a transition guard on `CLOSED` in its lifecycle (p10/01).
3. **Whose eyes do the inputs go through?** R9 reads a subject's records as the module install's service
   principal inside its consented `reads`, so a result does not depend on the owner's field security; R11's
   configuration pin is captured **as the owner** (p10/07 R10). The alternative reads everything as the owner
   and silently differs per person. *Recommend the split as written*: the owner's permission to **run** is the
   gate (R22), the consent screen lists the reads (p4/11 C10) as the review of what a calculation may see, and a
   pin the owner cannot read fails loudly (`PIN_UNREADABLE`).
4. **Volume of result events.** One record event per output record (R34) is right for subscribers and
   heavy for 500 000 trace rows. *Recommend per-output `events`, default `true`*, set to `false` by the
   package for trace tables; revisit when p10/19 (audit store) defines a bulk event.
5. **Storage and the snapshot's size.** Stored inputs (R9) make replay exact at the price of storage: a
   500 000-subject run of 10 KiB inputs is about 5 GB until closed and then kept or purged by
   `calc.inputs.keep-days-after-close`. p10/07's snapshot is for **configuration** (500 items, 1 MiB): a
   rate table of thousands of rows needs its limits raised for that tenant. *Recommend this split* over
   reading live data at compute time (not replayable) and over storing no inputs but a hash (replayable only if
   data never changes). Ask p10/07 whether `snapshots.max-bytes` may be raised per tenant to 16 MiB.
6. **p10/02 contract.** R18 calls p10/02's atomic engine in-process per subject group inside the chunk's own
   transaction and does not use its `Idempotency-Key` table. *Recommend confirming* that the engine is callable
   in-process with a caller-owned transaction (p10/02 R25 does so for a flow step).

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R4 | `calculation-runs.spec.ts › the catalog lists a kind with its schemas; a kind whose output has no unique key is refused at install` | black-box |
| R2, R3 | `calculation-runs.spec.ts › a calculator that imports the network or a clock is refused at install`; `core_wasm::calculators::tests::world_imports_only_log` | black-box; kn-core unit |
| R5 | `calculation-runs.spec.ts › an output collection refuses every writer but the engine` | black-box |
| R6, R13 | `calculation-runs.spec.ts › a second run of a key is version 2, needs a reason, and is refused while version 1 is active` | black-box |
| R7 | `calculation-runs.spec.ts › a filter plans only the subjects the owner can read; over max-subjects is 400` | black-box |
| R8 | `calculation-runs.spec.ts › a tenant stage between CALCULATED and CLOSED holds the close; an engine stage cannot be removed`; `core_calculations::stages::tests::engine_stages_are_fixed` | black-box; kn-core unit |
| R9, R11 | `calculation-runs.spec.ts › inputs are frozen at planning: a record edited after planning changes neither the result nor a retry or a verify; the configuration pin is the snapshot` | black-box |
| R10, R12 | `calculation-runs.spec.ts › results and trace rows are written with the run and subject set by the engine; an output the function sets itself fails the subject` | black-box |
| R14 | `calculation-runs.spec.ts › a module upgrade during a run does not change its digest`; `records_it::calculations::engine_digest_is_recorded_per_subject` | black-box; kn-core DB |
| R15, R16 | `records_it::calculations::create_enqueues_one_plan_job_in_the_runs_transaction`, `…::planning_resumes_after_a_crash`; `calculation-runs.spec.ts › the subjects route pages by cursor` | kn-core DB; black-box |
| R17 | `authz_it::calculations::calculation_chunks_refill_the_bounded_queue` | kn-core DB |
| R18 | `authz_it::calculations::a_refused_group_check_rolls_back_just_its_subject`; cancellation during the external engine call is covered by R21 | kn-core DB |
| R19 | `calculation-runs.spec.ts › a worker killed between commit and job deletion leaves one result per subject`; `records_it::calculations::repeat_chunk_is_a_no_op` | black-box; kn-core DB |
| R20 | `calculation-runs.spec.ts › retrying failed subjects recomputes only them, from the same stored inputs` | black-box |
| R21 | `authz_it::calculations::cancellation_discards_in_flight_results_and_an_expired_plan_stays_expired`; `calculation-runs.spec.ts › VERIFY replays stored inputs with the recorded engine and writes no result records` covers the closed-run refusal | kn-core DB; black-box |
| R22 | `calculation-runs.spec.ts › a member without RUN_CALCULATIONS cannot start a run; a revoked owner stops the next chunk`; `authz_it::calculations::results_carry_the_owners_attribution` | black-box; kn-core DB |
| R23 | `calculation-runs.spec.ts › a run bound at a node plans only its subtree and places each result at its subject's node` | black-box (p9 stack) |
| R24 | `calculation-runs.spec.ts › the first failed subject ends a default run; tolerate N lets N fail and a larger run fails TOO_MANY_FAILURES` | black-box |
| R25 | `calculation-runs.spec.ts › close needs every subject done; a closed run takes no writes and its snapshot cannot be deleted` | black-box |
| R26 | `authz_it::calculations::cancellation_discards_in_flight_results_and_an_expired_plan_stays_expired` covers the active-run cap and expired admission; `calculation-runs.spec.ts › a tenant can lower calc.chunk-size and cannot raise it above the tier`; `core_settings::seed::tests::calc_settings_are_at_most_inherited` | kn-core DB; black-box; kn-core unit |
| R27 | `authz_it::calculations::a_calculation_backlog_does_not_starve_another_tenants_flow`; R26 covers the cap | kn-core DB |
| R28 | `calculation-runs.spec.ts › a run past quota.calculation-subjects-per-month fails before computing` | black-box |
| R29 | `calculation-runs.spec.ts › a failed run is purged with its results; a closed run is not deletable`; `records_it::calculations::retention_never_touches_a_closed_run` | black-box; kn-core DB |
| R30 | `calculation-runs.spec.ts › verify matches a closed run exactly and writes nothing; a changed engine digest is refused; a non-deterministic stand-in fails NON_DETERMINISTIC` | black-box |
| R31 | `records_it::calculations::sampled_self_check_fails_a_nondeterministic_action` | kn-core DB |
| R32 | `core_calculations::hash::tests::vectors` (shared `hash-vectors.json`), `kn_module::calculator::tests::hash_vectors` | kn-core, kn-sdk-rust unit |
| R33 | `calculation-runs.spec.ts › the calculation.run tool waits for the run and raises Calculation.Failed; a repeated step makes one run` | black-box |
| R34 | `calculation-runs.spec.ts › the run's stages are audited and publish one event each`; `authz_it::calculations::calculation_output_can_suppress_record_events` | black-box; kn-core DB and NATS |
| R35 | `calculation-runs.spec.ts › another tenant's runs, subjects and results are invisible` | black-box (`TENANT_B_*`) |
| C4, C9 | `errors.yaml` check; `core_metadata::history::tests::change_source_calculation_is_allowed` | kn-protocol, kn-core |

Every rule in §2 and every change in §3 has a test above before the slice is built.

## 7. Contracts touched

kn-protocol: `schemas/calculations/calculation-kind.v1.schema.json` and `calculation-result.v1.schema.json`
(new), `schemas/calculations/hash-vectors.json`, (kinds are catalog rows of a package:
`records/calculation-kinds.json`), the system collection definitions `calculation-runs` (with its lifecycle,
p10/01) and OpenAPI `openapi/core/calculation-runs.yaml` (`GET|POST|PATCH|DELETE /api/calculation-runs[/{id}]`,
`GET …/{id}/subjects`, `POST …/{id}/subject-retries`, `GET /api/calculation-kinds[/{id}]`, every route
`x-kn-caller` and `x-kn-agent`, spec p8/04), `wit/kn-extension/calculator.wit` and the world `calculation`
(+ vectors), module manifest `calculators` and `actions[].pure`, `errors.yaml` (C9), `event-types`
(R34, with `examples/audit.*.json`), settings (`calc.*`, `quota.calculation-subjects-per-month`), `permissions`
(`RUN_CALCULATIONS`), the `calculation.run` and `calculation.close` `flow-tools` entries and the
`core.calculations.retention` job type. kn-sdk-rust: `kn-module`'s calculator guest SDK and stub. kn-core:
migration for `calculation_subject` and `calculation_subject_input` and the `CALCULATION` change source; `PlatformWriter::CALCULATIONS`.
**Test fixtures:** a deterministic calculator module in `kn-module-stub` (sums a subject's lines with
decimals, optionally refuses or loops) and a non-deterministic action stand-in for R30 and R31.

## 8. Docs to update

`kn-core/CLAUDE.md` (the `core-calculations` crate row, the queue kinds, the `calc.*` settings),
`kn-core/docs/system-collections.md`, `errors.md`, `docs/runbooks/calculations.md` (a stuck run, a failed
chunk, reading a lineage), `kn-sdk-rust/CLAUDE.md` (the calculator guest), `kn-dev/CLAUDE.md` rule 4 note that
chunk jobs run in their tenant's `TenantTx`, `inventory/features.yaml` (three rows), `specs/p10/README.md`
index, this status line. A **security PR**: it changes `core-metadata/src/actor.rs`, `core-wasm/` and
`core-modules/`, so it waits for Craig's review.

## 9. Implementation outcomes (2026-12-16)

Built, in `feature/p10-all`:

- **R3, C2, wasm half of R2.** `kn-protocol/wit/kn-extension/calculator.wit` (`calculate: func(input: string) -> calculation-verdict`, `ok(string)` or `refused(refusal{code, cause})`) and `calculation.wit` (world `calculation`: imports `log`, exports `calculator`). `core_wasm::check::CALCULATION_WORLD` (`kn:extension/calculation@1.0.0`) is a second world in `WORLDS`: the export must be `calculator`, and only `kn:extension/log` and `types` may be imported, so a guest that links WASI (clocks, random, files, environment, sockets) or `records` is `WASM_IMPORT_NOT_ALLOWED`. `Sandbox::compile_calculator` and `Sandbox::calculate` (new `calculate.rs`) run a call with fuel, memory and deadline limits and a frozen clock, and check the verdict against R10's output-size cap and the refusal's code grammar. A float or other shape check of the result document is the engine's job (`core_calculations::hash::floats`).
- **Guest fixture.** `core-wasm/tests/calculator-guest` (`build.sh`) builds `calculator-probe.wasm` (a core module for `wasm32-unknown-unknown`, made a component in the tests as the render probe is) and `calculator-std.wasm` (the same source for `wasm32-wasip2`, whose WASI imports the check refuses). Both are committed with their `.sha256`; the test `the_calculator_probes_are_the_vendored_builds` pins them.
- **R8, R24, R32** as pure code in `core-calculations` (`stages`, `policy`, `hash`) and the shared vectors `kn-protocol/schemas/calculations/hash-vectors.json`.

- **Contracts and schema (second batch).** Migration `0301_calculations.sql` (`calculation_kind`, `calculation_run`, `calculation_subject`, `calculation_subject_input`, all with RLS and node reach), the system collections `calculation-kinds` (a host catalog) and `calculation-runs` (read-only log, written by the engine), the permission `RUN_CALCULATIONS`, the 17 `calc.*` settings and `quota.calculation-subjects-per-month`, the error codes `CALCULATION_RUN_ACTIVE|CLOSED|FINAL|NOT_COMPLETE`, `CALCULATION_ENGINE_UNAVAILABLE`, `CALCULATION_INPUTS_PURGED` and the constraints `maxSubjects`, `outputNotUnique`, `lifecycleEngineStage`, and the audit events `calculation-run.{created,closed,cancelled,failed,verified}` with examples and the kn-audit catalog. Nothing reads or writes these tables yet.

- **Change source (third batch).** `ChangeSource::Calculation` (`CALCULATION`, migration 0301 widens `data_record_version.change_source`; `record-version` and `record-transitioned` schemas), `Request::calculation` and `core_api::records::calculation_call` (`Origin::Calculation`: a result row written as the run's owner through the record entry, as a bulk row is, with every stage, bindings and the owner's field access; the owner's attribution is the ordinary stamp). Tests `core_metadata::history::tests::change_source_calculation_is_allowed`, `core_authz::field_access::scans::calculation_source_is_set_only_by_its_constructor`. Decision: result rows go through the owner's identity, so no `PlatformWriter::CALCULATIONS` is needed for them; the writer remains only for R5's `derivedRow` refusal (a collection named by a kind refuses every writer but this path) and the run's own row writes.

- **Run engine (fourth batch).** kn-core `calculations`: `POST` creates a run and enqueues `core.calculation.plan` in one transaction (R15, key advisory lock, `409 CALCULATION_RUN_ACTIVE`, a new version supersedes a `CALCULATED` one); the plan job pins the configuration with p10/07's capture, resolves subjects and stores their input documents in batches that resume after a crash (R16 to R19); chunk jobs compute outside any transaction, write each subject's result rows and settle its row in one savepoint (the `PENDING`→`SUCCEEDED` update is the exactly-once key), obey the failure policy, and enqueue the next chunk, at most `calc.max-parallel-chunks` live (R20 to R24). `PATCH` cancels or closes (R21, R25); `subject-retries` resets failed subjects (R20); `GET` lists runs and subjects (R6, R16). Audit events `calculation-run.created|closed|cancelled|failed` (R34). The engine is the `Engines` trait; no engine is wired in `serve` until `capabilities.calculators` exists. Simplifications to fix later: inputs and subjects are read as the run's owner, not an install's service principal; `QUEUE_TIMEOUT` is not enforced. A later version can reuse a readable snapshot with `snapshotFrom`. Tests: DB `authz_it::calculations::{a_run_calculates_every_subject_and_closes, a_new_version_supersedes_a_calculated_run, a_refused_subject_fails_a_stop_run_and_a_tolerated_one_does_not}`; OpenAPI `kn-protocol/openapi/core/calculation-runs.yaml`.

- **VERIFY, purge, retention, quota, flow tools (fifth batch).** VERIFY runs (R30): key `verify:<run id>`, copy the verified run's subjects and stored inputs, compare hashes, write nothing, `FAILED NON_DETERMINISTIC` on any difference or missing subject, `calculation-run.verified`; `409 CALCULATION_RUN_NOT_COMPLETE|INPUTS_PURGED|ENGINE_UNAVAILABLE` on create. Quota R28: `quota.calculation-subjects-per-month` is consumed at the end of planning, `FAILED QUOTA_EXCEEDED`. Purge (R29): `DELETE /{slug}/api/calculation-runs/{id}` for `CANCELLED`/`FAILED` runs enqueues `core.calculation.purge`, which deletes the result rows as the owner through the record entry, then the run (`409 CALCULATION_RUN_CLOSED|ACTIVE`). Retention (R29): `core.calculations.retention` (seeded schedule `calculations-retention`) deletes final runs without result rows older than `calc.retention.max-age-days` and stored inputs of closed runs older than `calc.inputs.keep-days-after-close`; both settings default to 0 (keep); a closed run is never deleted. Flow tools (R33): `calculation.run` and `calculation.close` as step tools (`Calculation.Invalid|Forbidden|NotFound|Conflict`). `calculation.run` parks the flow with the calculation's identifier. Scheduled checks take new transactions under the flow's node context and release the worker between attempts. Failure and cancellation are catchable. Idempotency is the step's savepoint: the run commits with the step, so a resumed step never makes a second run. Tests: `authz_it::calculations::{a_verify_run_matches_a_closed_run_and_flags_a_changed_result, a_cancelled_run_is_purged_with_its_rows}`.

- **Module host (sixth batch).** The manifest has no `capabilities` member, so calculators are a top-level `calculators` list parallel to `validators` (`{key, runtime: wasm, wasm: {component}, timeoutMs?}`), and `actions[].pure` is a boolean; the spec's `capabilities.calculators` reads `calculators`. Install-time checks (`INVALID_MANIFEST`): `calculatorWorld` (a calculator's component is of the world `kn:extension/calculation@1.0.0`, and a hook or validator's is not), `pureAction` (a pure action is plain `http`: no permission, no `async`, not `direct`). A plan that adds a calculator widens (`plan.rs`). The wasm engine (`calculations::wasm_engine::WasmEngines`) resolves the kind's `owner` (`module:<id>`) and `engine.capability` to the enabled install's stored version, reads the component through the version store, checks its pinned digest, compiles it once per digest on the compile pool (a bounded in-process cache) and runs it under the tenant's `wasm.*` limits and share; a run that recorded another digest finds no engine (`ENGINE_UNAVAILABLE`), the simplification of R14's per-run engine pinning. The action engine (`calculations::action_engine`, `core_modules::pure_action`) calls a pure action over the install's signed HTTP call outside any flow, with the breaker and admission of an action call; R31's sampled second call applies to it (`authz_it::calculations::sampled_self_check_fails_a_nondeterministic_action`). A run records `{type, digest, module, moduleVersion}`. The guest SDK is `kn_extension::calculator` (`Calculator`, `export_calculator!`, `hash::of`; test `kn_extension::calculator::tests::hash_vectors` on the shared vectors), not `kn_module`, which is the host-side service SDK.
- **R4, R5 (seventh batch).** `calculations::kinds` validates a kind on write (subject and output collections are active user collections, the run, subject and line fields exist, the output holds a unique constraint over exactly those fields, else `400 outputNotUnique`) and refuses to delete a collection or field a kind names (`409 IN_USE`). `calculations::derived::OutputGuard`, an access hook on every collection, refuses any write to an output collection that is not a calculation run's result row (`HookContext.calculation`, set from `Request::calculation`): `403 derivedRow`. It costs one indexed-by-tenant query per user-collection write in a tenant that has kinds (none for a platform transaction). `QUEUE_TIMEOUT`: the plan job fails a run `QUEUED` longer than `calc.queue-timeout-minutes`.

- **R8 stage configuration.** The core package seeds the default calculation lifecycle. An active
  lifecycle on `calculation-runs.status` can define the review path. Direct stage changes enforce
  the configured permission, reason and guard. A calculation approval request is submitted by the
  run owner, and a completed approval can fire the configured approval-only transition in the
  same transaction as the decision.
- **R34 record events.** Run creation and each stage change enqueue a record event with its old
  and new stage where applicable. An approval event names the approval request that fired the stage.

- **R18 subject checks.** The chunk shares a write session across a subject's outputs, then runs
  group checks over the saved rows before releasing the subject's savepoint.
- **R34 output events.** An output with `events: false` commits its rows and history without
  publishing output record events. Outputs publish by default.
- **R17, R21 and R26.** The planner checks queue expiry before admission and defers within the remaining
  time when the tenant-wide active cap is reached. The chunk queue refills its configured window
  as chunks finish. A live test cancels while the engine is running, verifies the
  subject stays pending without output, and verifies that expiry wins when a slot becomes available.

Deferred, with the reason:

- Module-owned kinds resolve subjects under the run owner (R7) and assemble the frozen input under
  the enabled install’s consented service principal (R9). Core-owned test kinds use the owner.
  The configuration snapshot and result attribution remain the owner’s.
- **Native calculators and native pure actions**. WASM engine versions can be reopened after upgrade.
- **Wasm artifacts:** the probe guests and the vendored stub are unchanged; no guest or WIT file changed, so none was rebuilt.
- Further cases in `calculation-runs.spec.ts` and the original test map remain open. The open questions of section 5 keep their recommendations.


### Follow-up in #1106

R9 uses the install principal’s profile for subject and named input values, with the run’s
node-bound transaction. The named inputs also honor sparse `fields`. R16 resumes from the
persisted subject identities, saves contiguous ordinals and serializes each planning batch
against the run row. R19 and R20 have live worker tests for reclaiming a lease after a committed
sub-batch, retrying from frozen input after the live subject changes, and a no-op retry.
A restarted chunk walk increments a durable generation on the run. Existing queued jobs use
generation zero. Stale jobs cannot settle results, increment counters or fail the new walk.
