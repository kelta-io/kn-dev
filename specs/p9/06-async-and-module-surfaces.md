# P9.06 — Async and module surfaces

> **Status:** 🟢 Built (2026-12-13), in review: the implementation PR on
> `feature/p9-06-async-and-module-surfaces`. Craig decided §5 Q1–Q4 as recommended ("Accept all
> four", 2026-12-13). The reviewer bot reviewed the spec at `c41be96ee` (5 blockers, 19
> should-fix, 15 nits); every finding is answered (§9). Departures recorded in the PR body.
> **Amended 2026-12-13 by spec [p5/01](../p5/01-delegated-tokens.md) C22–C28** (Craig's decision,
> p5/01 §5 Q4): R46 gains an exception for a route that also declares `principal: true`, whose
> call carries the install's principal token beside the delegated token. Not built yet.
> **Security slice:** it decides at which node every piece of deferred work acts: flow runs, queue
> jobs, schedules, approvals, bulk jobs, events and their deliveries, module calls, kn-files'
> parent checks and kn-mcp's tools. It also adds the node to the audit log. Each of these runs on
> a security path or adds one (CLAUDE.md rule 10; §8 lists the new ones). Craig reviews this spec
> and the implementation PR.
> **Repos:** kn-sdk-rust (`kn-jobs`, `kn-outbox`, `kn-nats`'s envelope, `kn-jose`'s call claims,
> `kn-module`, `kn-audit`, `kn-telemetry`), kn-core, kn-files, kn-mcp, kn-protocol; tests in kn-dev
> `acceptance/org-tree/` · **Extractor session:** the session that adds this file ·
> **Implementer session:** a different session (CLAUDE.md → Spec workflow). It starts once slices
> 03 and 04 are built (README → Order and waves, wave 4).
> **Reference:** none for the tree ([`README.md`](README.md)): today's Kelta has no node inside a
> tenant. It was read for the jobs this slice keeps: a flow runs as its trigger's user or as
> `runAs`, a schedule runs as its `runAs`, an approval goes to resolved approvers, a module
> receives events and calls back. Every claim about kn-dev was checked at `ef353d625`.
> **Amended by p5/01 C22–C28** ([kn-dev spec p5/01](../p5/01-delegated-tokens.md), 2026-12-13): R46 (on a `principal` route the module also holds its principal's token, for its own state filtered to the caller, C26).

Terms are the README's (→ Terms): provider, org tree, node, assignment, active node, reach. "02
R<n>", "03 R<n>" and "04 R<n>" are slices 02's, 03's and 04's rules. A **binding** is the
`(node, assignment)` a credential carries (02 R25); the **bound node** is the node a `TenantTx` was
opened with (03). A **hop** is one step where work leaves a transaction and is picked up by another:
a queue job, an outbox row and the NATS message it becomes, a flow step, a wait's resume, a bulk
batch, a module delivery or call. **Work** is anything that runs at a hop. A **node context** is
`{orgNode, orgAssignment, boundAt}` (D1). **System work** is work that acts for no user and binds
the root under a label (03 R38).

## 1. Scope

Inventory row: `core.authz.org-reach` (stays `planned`; slice 05 finishes it, §8).

Slice 03 bound every request's transaction to the caller's node. Everything that runs later, in
another transaction, still binds the root under a label (03 R38, §4 "record-triggered flows and
jobs act with the root's reach"). This slice gives that work a node and makes each hop check it:

- **The carrying rule.** Work stores a node context, never a set of node ids. Every hop opens a
  fresh `TenantTx` bound to the stored node, re-reads reach from the closure (03 C19) and checks
  the context is still alive before its first statement. No hop can widen reach: new work is bound
  at the enqueuer's node or a node inside its reach (R1–R8).
- **Flows.** A run has a node: the launcher's, the triggering record's or event's, the root, or
  a fan-out node. `runAs` is bounded by its user's live assignments, and steps run at the run's
  node (R9–R20).
- **Schedules.** A scheduled flow runs at the root, or once per node of a type (R21–R25).
- **Approvals, bulk jobs, documents, operation plans** carry the node of their record or creator
  (R26–R35).
- **Events.** The envelope and the outbox carry `orgNodeId`. Consumers that start node work bind
  the event's node. Module deliveries name it (R36–R42).
- **Modules.** Call claims carry the caller's binding. A module route declares its tree scope, and
  the module SDK exposes the node (R43–R49).
- **kn-files and kn-mcp** decide at the caller's binding and open below the root (R50–R55).
- **The audit log** names the actor's node, and an ancestor read is audited (README decision Q2)
  (R56–R61). Spans carry `kn.org_node.id` (R62).
- **Node delete and the root-binding list** (R63–R65).
- **Surface tags.** Slice 04's `root-only until: p9/06` operations open here (R66).

Where this slice meets slices 05, 07 and 10, its assumptions are A1–A6 (05 and 07 merged while this spec was in review):

- **A1 (05, merged).** Slice 05 opens realtime, `_search`, records' `_aggregate` and `_history`,
  metrics, list views and exports. Its surfaces that return rows (`_search` hits, `_history`) are
  ancestor reads under R57: whichever of 05 and 06 is built second adds R58's call to them (05
  names no audit). Counts (`_aggregate`, metrics) return no rows, and realtime messages carry no
  record data (R41). Realtime decides from the event's images, not the envelope (05 A3): a move has
  two nodes and the envelope one. The envelope's `orgNodeId` serves the consumers that start work
  (R39) and module deliveries (R40); search's indexer stays root-labelled (05 A3, R65).
- **A2 (05).** This slice opens `flow-runs/_aggregate` itself (R66): it reads `flow_run` under the
  same reach policy as the list, so it needs nothing from 05.
- **A3 (07).** User lookups stay as slice 07 leaves them. Approver resolution (user by email,
  record field, submitter's manager) reads `users` root-labelled, as today; R28 then filters the
  approvers by node. A node admin's view of the audit log is slice 07's (or 13's); this slice keeps
  `audit-events` a `root` collection (R60).
- **A4 (10).** A webhook flow runs at the root (R13). Slice 10 binds a guest at a custom host's
  node (10 R33, `hnid`), but a webhook URL names a flow, not a node, so the host does not choose
  the run's node.
- **A6 (07, merged).** 07 R31 refuses a delegated (kn-mcp) request bound below the root on every
  node-administration operation, reads included, "until slice 06 decides delegated
  administration" (07 A4). This slice decides it: the refusal stays (R67).
- **A5 (05).** kn-mcp's catalog reads (`collection-definitions`, `_search`) stay `root-only` until
  slice 05; below the root kn-mcp lists only the tools that need none until then (R54).

## 2. Behavior

The reference has no node, so the Reference column names where each rule comes from: the README's
design calls (DC n), decisions (README Q n) and the earlier slices' rules.

### The node context and the hop check

| # | Rule | Reference |
|---|---|---|
| R1 | **Work stores a node context, never a reach.** Every queued or waiting unit of work stores `org_node_id uuid NOT NULL`, `org_assignment_id uuid NULL` and `bound_at timestamptz NOT NULL`. The executor opens a fresh `TenantTx` with `NodeBinding::node(org_node_id)` and reads reach from the closure in that transaction (03 C19). No column, payload or message holds a list of node ids. Kinds of work: a `job_queue` row and its `job_queue_dead` copy (R6), a `flow_run` and its wait rows (R9), a `bulk_job` (R30). An outbox row is not work: it stores only the node its event is about (R37), and the relay stays a `PlatformTx`. A row with no assignment sits at the root: `CHECK (org_assignment_id IS NOT NULL OR org_node_id = tenant_id)` on `job_queue`, `job_queue_dead`, `flow_run` and `bulk_job`, so node work always names the assignment it acts through. | DC 3; 03 C19 |
| R2 | **New work narrows, never widens.** kn-jobs' enqueue takes a `NodeContext` made in exactly one of three ways, and there is no other constructor: <br>• `NodeContext::bound(&mut tx)`: the enqueuing transaction's own binding (its node and the caller's assignment). It runs R3's check in that transaction, so an enqueue under a node or assignment that is already suspended fails (`ContextError::Ended`, the request's `403 ORG_CONTEXT_ENDED`), and it stamps `boundAt` with the check statement's `clock_timestamp()`. Work that continues other work copies the parent's `boundAt` instead (R17); <br>• `NodeContext::narrowed(&mut tx, node, assignment, bound_at)`: a node in the transaction's reach, checked with the E1 closure probe (03 R7) in the same transaction, and the actor's `boundAt` carried from where the actor was checked (the RecordChanged payload's `actorBoundAt`, R11). A node outside reach is `ContextError::OutOfReach`, and nothing is enqueued; <br>• `NodeContext::system(label)`: the root, no assignment, `boundAt` = now. Each label is listed in the crate's `ROOT_BINDINGS` with its reason (03 R38, R65). <br>A transaction bound at node N can therefore enqueue only work at N or below. Core never sees a credential's `iat` (02 R26), so `boundAt` is the time the enqueuing transaction last saw the context alive. A suspend or cutoff that commits after that check stamps a cutoff later than `boundAt`, and R3 (b) or (c) ends the work at its next hop; one that committed before is seen by the check. | DC 3, DC 11; 02 R26, R34 |
| R3 | **Every hop checks its context before its first statement.** For work whose context has an assignment, the executor runs one check query in its new transaction, `core_org_tree::hop::check(tx, &ctx, actor)`, and stops at the first failure: <br>(a) the node exists, else `node-deleted`; <br>(b) the node is not effectively suspended (01 `effectively_suspended`), and `boundAt` is after the effective access cutoff of the node and each ancestor (02 R34, compared in whole seconds as 02 C17 does), else `node-suspended`; <br>(c) the assignment is live (02's live rule: `ACTIVE`, node not effectively suspended, user `ACTIVE`), belongs to the work's actor, and `boundAt` is after its own `access_cutoff_at`, else `assignment-ended`; <br>(d) the assignment's node is an ancestor-or-self of the work's node (a closure probe), else `out-of-reach`. A move can break (d): a node moved out from under the assignment's node. <br>System work runs (a) only. The work's own row is read under the binding, so a hop never reads its context through a root binding. <br>**Found while building (after 07 merged):** 07 R14 made `org_assignment` tree-scoped with a bound-user read branch, so a hop bound at its node with no user could not see an assignment above that node, and (c) read every such context as ended. A hop now binds `NodeBinding::assigned(node, assignment)`, and `org_assignment`'s read policy gains the branch `id = app.current_org_assignment` (kn-db sets it below the root for a binding that names its assignment; migration 0137 replaces `org_node_reach`). It reads exactly the one row the work acts through; writes keep the reach. **Decided (Craig, 2026-12-13): approved as built.** | 02 R34, C17; DC 11; 07 R14 |
| R4 | **A failed hop ends the work for good.** The work is not retried, and no later event revives it: <br>• a flow run ends `FAILED` with error `Flow.OrgContextEnded` and `details.reason` set to R3's reason. The engine ends the run before the interpreter runs, so no `Retry` or `Catch` (`States.ALL` included) ever sees the error, as with the run's own timeout (p3/03 C8). Its waits are closed, and its pending signals are dropped as for a cancel (p3/08); <br>• a queue job is moved to dead with the reason; <br>• a bulk job ends `FAILED` with `errorCode` `ORG_CONTEXT_ENDED`; <br>• an audit event `work.org-context-ended` records the kind, id, node, assignment and reason. <br>Resuming the node or the assignment later restores nothing: the cutoff is durable (02 R34). Work started after the resume gets a new `boundAt` and passes. (§5 Q1, decided.) | 02 R34; p3/03 C8; §5 Q1, decided |
| R5 | **A retry or replay is new work at the same context.** A flow run's retry (p3/03 C13), a dead job's replay and a dead outbox row's replay each keep the stored node and assignment and take `boundAt` = now. They pass R3 only if the context is alive now. `job_queue_dead` and `outbox_dead` carry the same node columns as their live tables (R6, R37): `move_dead` copies them and `dead_replay` restores them, so a replay never falls back to the root. `RetryCovered` (p3/03 C13) compares the retrying caller's profile with the profile of the run's stored `org_assignment_id`, not the root assignment's. A retry of a run that ended `Flow.OrgContextEnded` is allowed and runs if the context has come back. | p3/03 C13 |

### Queue jobs (kn-jobs)

| # | Rule | Reference |
|---|---|---|
| R6 | `job_queue` and `job_queue_dead` gain `org_node_id uuid NOT NULL`, `org_assignment_id uuid NULL`, `bound_at timestamptz NOT NULL` (kn-jobs `sql/jobs.sql`), with R1's check. `enqueue` takes a `NodeContext` (R2); the old signature is removed, so no caller can enqueue without one. The migration backfills queued and dead rows with the tenant root and `bound_at` = the row's `created_at` (nothing is in production, so no queued node work exists to lose). | rule 4 |
| R7 | **Every transaction of a job binds its node.** The claim stays one labelled `PlatformTx` `job-claim` (p3/01). Each of the worker's own tenant transactions (`load`, `finish`, `retry`, `release`, `renew`, `give_up`) binds the job's `org_node_id`, and the first runs R3 before the handler is called. `begin_tenant` without a node is no longer reachable from the worker. The handler receives the job's context (`Job::context()`) and a `JobDb` that opens only transactions bound to that context (`JobDb::begin`); a handler that needs a root-labelled transaction opens it by its `ROOT_BINDINGS` label, and the scan test (R65) lists each such call. The handler passes the context, narrowed only through R2, to the work it enqueues. | p3/01; 03 R38 |
| R8 | `job_queue` stays a platform-claimed table without `org_node_reach` (03 R12 exception, reason "claimed across tenants by the worker; its node is checked at enqueue (R2) and at run (R3)"). The kinds whose work acts for no user (`modules.lifecycle-notice`, `modules.health-probe`, `core.oidc-discovery`, `core.config-git.push`, `org-node-pat-revoke`, `core.sandboxes.*`, retention job types) enqueue `NodeContext::system` with their labels. `core.flow-step`, `core.records.bulk` and `core.job-run` of a `flow.run` schedule carry the run's or the job's context. | 03 R38 |

### Flow runs

| # | Rule | Reference |
|---|---|---|
| R9 | `flow_run` gains `org_node_id uuid NOT NULL`, `org_assignment_id uuid NULL` and `bound_at` (R1's check). The packaged system collections `flow-runs`, `flow-run-steps` and `flow-signals` change from `treeScope: root` to `node` with `treeReads: down` in core's package, and `flow_run_step` and `flow_signal` carry their run's node. Their tables are made by migrations, not by a DDL session, so the migration installs the policy set through kn-db's `tree_policies(scope, reads)` text (a SQL function kn-db's migrations define once and core's migration calls), and `catalog_follows_conventions` checks the stored text equals `tree_policies`' for each table. The run's node never changes. The API serves the relationships `orgNode` and `orgAssignment` on `flow-runs` (read-only). The other job collections keep `root`: `flows`, `scheduled-jobs`, `job-runs`, `module-tasks`. | DC 11; 03 R7, R11, R13 |
| R10 | **A manual launch runs at the caller's binding.** `POST /api/flow-runs` (and a member launch, p8/19) stores the caller's `nid`, `aid` and the credential's `iat` as `boundAt`. A delegated launch (p5/16 C8) stores the delegated token's binding, which 02 R18 bound to the source assignment. | DC 11; 02 R18 |
| R11 | **A record-triggered run runs at the record's node.** The RecordChanged payload gains `actorOrgAssignment` (the writer's bound assignment, or `null` for a system writer) and `actorBoundAt` (the `boundAt` R2's check stamped in the write's transaction). The envelope carries the record's node after the write (R36). `flow_records` starts each run with `NodeContext::narrowed` at that node: <br>• when the actor is the writer, the context's assignment is `actorOrgAssignment` and its `boundAt` is `actorBoundAt`. The writer's transaction could write the record only inside its reach (03), so the record's node is in that assignment's subtree; <br>• when `actorOrgAssignment` is `null`, or the actor is `runAs` (no active writer, or an approval change, p3/07), R14 picks the assignment and `boundAt` is now. <br>The run's start state (`$.record`, `$.trigger`) is projected as the chosen assignment reads it, in a transaction bound at the run's node, never at the root profile. A record moved by the write triggers at its new node. The payload's `previousOrgNodeId` (R36) is available to the condition and to `$.trigger`, and the run never binds there. | DC 11; p3/07 |
| R12 | **An event-triggered run runs at the event's node** (`orgNodeId`, R36), as `runAs` with R14's assignment. A platform event (no `orgNodeId`) triggers no tenant flow, as today. | DC 11; p3/09 |
| R13 | **A webhook run runs at the root**, as `runAs` with R14's assignment (a live root assignment, R16's rule). A webhook URL names a flow, not a node, so a guest binding at a custom host's node (10 R33, `hnid`) does not choose the run's node: the sender cannot pick a node by picking a host. | 03 R38; 10 R33 |
| R14 | **`runAs` acts only through one of its user's live assignments that covers the run's node, and only one its grantor covered.** For a run at node N that acts as `runAs` user U, the context's assignment is U's live assignment whose node is the nearest ancestor-or-self of N (a user holds at most one assignment per node, 02 R1). Its profile must be covered, in the compiled bundle at run time, by the profile of the user who last saved the flow or schedule (`RunAsCovered`'s comparison, R15). If U has no covering assignment, or the grantor no longer covers it, the run is created `FAILED` with `Flow.RunAsOutOfReach` (`details.node`, `details.reason` `no-assignment` or `not-covered`), and nothing runs. The run then reads and writes N's reach with that assignment's profile, never more (R18). | DC 11 |
| R15 | **`runAs` cannot exceed its writer's grant.** `RunAsCovered` (p3/06 C17 (c)) now checks the writer's profile against **every** live assignment profile of the target user, not only `users.profileId` (the root assignment's profile). It runs on `flows` and `scheduled-jobs` saves, as today: `400 runAsNotPermitted`. These config rows are written only at the root (04: `config*` and the collections are `root-only`), so the definer's reach is the whole tree and R14 is the bound at run time. | DC 11; p3/06 C17 |
| R16 | **`runAt` lets a flow run at the root.** `flows` gains `runAt`: `trigger` (default) or `root`. With `root`, a record-, event- or schedule-triggered run binds the root instead of the trigger's node, and a fan-out schedule of the flow is `400 fanOutNotSupported` (a root run has one node). A root run needs `runAs` (`400 runAsRequired` at `/data/attributes/runAs`), and the `runAs` user needs a live root assignment at save (`400 runAsNotAtRoot`); R14 then picks that root assignment at run time. `runAt` on a `manual` trigger is `400 notApplicable` at `/data/attributes/runAt`: a launch runs at the caller's binding. A webhook flow always runs at the root (R13). (§5 Q2, decided.) | §5 Q2, decided |
| R17 | **Retries, children, branches and maps keep the parent's context.** A retry keeps the original run's node and assignment (R5). A subflow, a parallel branch and a map item copy the parent run's node, assignment and `boundAt`. The engine's `flow_run` insert takes the context only from the parent row or from R10–R16, never from a step's input. | p3/03 |
| R18 | **Each step runs at the run's node.** `core.flow-step` jobs carry the run's context (R7). The engine re-reads the run row in the step's transaction and refuses a mismatch between the job's context and the run's (`Flow.OrgContextEnded`, reason `mismatch`, a defect that is logged as an error). `RecordGate::run_identity` takes the binding: it reads the actor at `Bound::Assignment(org_assignment_id)` instead of `Bound::Root` (`core-authz/src/records.rs`), so the step's tools see the assignment's profile, and RLS limits them to the node's reach. A run's tools write in the step's node-bound transaction, a `PlatformWriter` tool (the document store, `PlatformWriter::APPROVALS`) included: no tool of a run at a node opens a root-bound transaction. A record tool on a `root` system collection (`users`, `profiles`, …) from a run below the root fails with `Record.Forbidden` and `details.reason` `root-collection`, as 03 R36 refuses the same read over HTTP. A run at the root (an assignment at the root, or `runAt: root`) keeps the root binding. | 03 R36, R38 |
| R19 | **A wait resumes at the run's node and checks the context.** A resume, a signal and a timeout are hops (R3). A signal sent by a caller bound at node M reaches only runs in M's reach: `flow_signal` is tree-scoped at the run's node (R9), and `createFlowSignal`'s run reference is read under the caller's binding, so a run outside reach is `400 reference` at `/data/relationships/run`, as a missing run is today (03 R28). | p3/08; 03 R28 |
| R20 | **A module task runs only in a root run.** A flow `kind: module` task is sent with the install's principal token, which holds a root assignment (DC 8): from a run below the root it would read or write the whole tenant, and its answer would land in output the run's node can read. A `kind: module` task in a run whose node is not the root fails the run with `Flow.ModuleTaskAtNode` before the call is sent (not catchable, as R4). In a root run, the task's call claims carry the run's `nid` and `aid` (R43). `module_task` rows stay a root-scoped table. (§5 Q4, decided.) | DC 8; p4/04 |

### Schedules

| # | Rule | Reference |
|---|---|---|
| R21 | **A schedule runs at the root by default.** A `scheduled-jobs` row without `fanOut` runs its job at the root. A `RunsAs::User` job type with `runAs` needs that user's live root assignment at save (`400 runAsNotAtRoot`, at `/data/attributes/runAs`) and at run (R14 at the root; else the run is `FAILED` with `Flow.RunAsOutOfReach`). With `fanOut`, the root assignment is not needed: R23 checks each node instead. | DC 11 |
| R22 | **`fanOut` runs a schedule once per node of a type.** `scheduled-jobs` gains `fanOut`: `null` or `{nodeType}`. `nodeType` is an `x-kn-ref` to `org-node-types` with restrict delete: deleting a type a schedule names is `409 IN_USE`. The root type is `400 rootTypeNotAllowed`. Only job types whose `job-types` entry says `fanOut: true` take it, otherwise `400 fanOutNotSupported`; this slice marks `flow.run` alone. | DC 11 |
| R23 | **A fan-out tick runs in bounded batches and is not detached.** Each tick makes one `job_run`. `flow.run` is a detached type (a job run ends with its one flow run, p3/03); a fan-out tick is not: its `job_run` ends `SUCCEEDED` once every batch has committed, `FAILED` if a batch fails past the job's retries, and its runs reference it only through `fan_out_job_run_id` (R24) with `job_run_id` null, so migration 0053's unique `(tenant_id, job_run_id)` index still holds for detached runs. The handler pages the tenant's nodes of the type in id order: active nodes only, skipping effectively suspended ones. It works in batches of `jobs.fan-out.batch-size` (setting, default 200, 1–1000). Each batch is one root-labelled `TenantTx` (`fan-out`, R65) that, for each node N, starts a run at N with R14's assignment for `runAs`. A node `runAs` does not cover gets no run. The `job_run`'s cursor (the last node id) commits with each batch. A schedule's `overlap: skip` skips a tick while the previous tick's `job_run` is still `RUNNING`. | DC 11; p3/03 |
| R24 | **A fan-out is idempotent.** `flow_run` gains `fan_out_job_run_id` with a unique `(tenant_id, fan_out_job_run_id, org_node_id)`. A batch retried after a crash starts no second run at a node. | rule 8 |
| R25 | **A fan-out reports what it skipped.** The `job_run` output is `{started, skipped: {suspended, outOfReach}}` (counts). A node that is created or moved under the type mid-tick is picked up if its id sorts after the cursor, else at the next tick. | — |

### Approvals

| # | Rule | Reference |
|---|---|---|
| R26 | `approval_request` and `approval_assignment` gain `org_node_id` (the record's node at submit) and become tree-scoped `node`, `treeReads: down`. The `approval-requests` and `approval-assignments` system collections declare `treeScope: node`, so 03's catalog check and kn-db's rendered policies hold them like any user collection's table. | 03 R7, R12 |
| R27 | **A record with a pending request cannot move.** A write that changes the record's `orgNode` while it has a `PENDING` request is `409 RECORD_LOCKED` (p3/11 C11), whoever writes: the `ADMIN_ONLY` exemption and the platform writers' pass cover field updates, not a move. The request's node and its record's node therefore stay equal. Recalling or cancelling the request first lets the record move. | p3/11 C11 |
| R28 | **Approvers are filtered by node.** Approver resolution (user by email, record field, submitter's manager) runs as today (A3). A resolved user without a live assignment that covers the request's node (ancestor-or-self) is skipped as unavailable, as an inactive user is today. A step left with no available approver follows p3/11's no-approver rule. | p3/11 |
| R29 | **Deciding needs the node in reach.** `PATCH /api/approval-assignments/{id}` reads the assignment under the approver's binding. An approver bound outside the request's node's reach gets `404 NOT_FOUND`. The same approver bound at an ancestor-or-self decides. A decision's field updates run through the pipeline as the approver at that binding, or, for `PlatformWriter::APPROVALS`, in a `TenantTx` the root-labelled decision transaction cannot use: the writer opens `NodeBinding::node(request node)` for its writes. | p3/11 |

### Bulk jobs, documents, operation plans, agent views

| # | Rule | Reference |
|---|---|---|
| R30 | `bulk_job`, `bulk_job_row` and `bulk_job_result` gain `org_node_id` (the creator's bound node), `org_assignment_id` and `bound_at` (R1's check). The packaged collections `bulk-jobs` and `bulk-job-results` change to `treeScope: node`, `treeReads: down` (R9's migration rule). `GET /api/bulk-jobs`, `GET /api/bulk-jobs/{id}` and `…/{id}/results` list in reach. | p6/09 |
| R31 | **Batches run at the job's node as its owner's assignment.** `core.records.bulk` jobs carry the job's context. Each batch runs R3, then `run_identity` at the stored assignment (R18). A row naming a record outside the node's reach fails as `NOT_FOUND` in the results, like a missing record. The existing credential check (`store::credential_live`) stays. | p6/09 |
| R32 | **Generated documents sit at their record's node.** `document` rows gain `org_node_id` = the source record's node at generation; the `documents` collection changes to `treeScope: node` (R9's migration rule). `POST /api/documents` runs in the caller's bound transaction, so it reads only records in reach. The flow tool `document.generate` runs in the step's transaction (R18). Document templates stay root config (R35). | p6/12 |
| R33 | **An operation plan is the caller's own and is consumed only at the binding that drafted it.** `operation_plan` stores `org_assignment_id`, the drafting request's assignment. For a non-root binding, `listOperationPlans` and `getOperationPlan` serve only plans whose `requestedBy` is the caller and whose `org_assignment_id` is the caller's `aid`; p8/06 R10's `VIEW_SETUP` branch (every plan of the tenant) applies only at the root. Consuming a plan (`Kn-Operation-Plan`) with a credential bound to another assignment is `409 PLAN_MISMATCH` with the new reason `binding`. Plans stay a user-scoped table, a 03 R12 exception with that reason. | p8/06 R10 |
| R34 | **Agent views and launchable flows are the caller's own.** They render definitions for the caller's profile, which 02 takes from the bound assignment, and return no record data. They open as `self` (R66). | p8/10, p8/19 |
| R35 | **Document templates, approval processes and flow definitions stay root-written config.** This slice opens no config write below the root (slice 07 decides node admins' writes). | 04 table |

### Events and the outbox

| # | Rule | Reference |
|---|---|---|
| R36 | **The envelope carries `orgNodeId`.** `platform-event.v1` gains the required key `orgNodeId` (`uuid` or `null`), written right after `tenantId` in the key order the schema fixes (its golden examples are updated). It is `null` exactly when `tenantId` is `null` (a platform event); a tenant event always names a node of its tenant. Its value is the node the event is about: <br>• a record event: the record's node after the write; a delete names the node the record had. A move adds `previousOrgNodeId` to the RecordChanged payload; <br>• an `org-node.*` event: that node; <br>• an audit event: the actor's bound node (R56); <br>• a `ConfigChanged` and every other core event: the root; <br>• a module's published event: R48; <br>• kn-identity's, kn-notify's and kn-files' events: the actor's bound node from the request's verified assertion (`nid`), else the root (kn-identity's sign-in events, which have no binding yet, name the root; kn-notify's message events name the message's node, 08 R19). <br>`kn_nats::PlatformEvent` and `EventContext` gain the field, and each emitter fills it from the transaction (R38). | DC 3; 08 R19 |
| R37 | **The outbox row stores the node.** `outbox` and `outbox_dead` gain `org_node_id uuid NOT NULL` in every tenant outbox schema (`kn-outbox` `sql/outbox.sql`: core, kn-identity, kn-notify, kn-files); platform rows live in `platform_outbox`, which is unchanged. The migration backfills with the tenant root. The relay sets the NATS header `X-Org-Node-Id` beside `X-Tenant-Id`, and kn-nats' consumer verdict refuses a message whose header differs from the envelope's `orgNodeId`, as it does for `X-Tenant-Id`. Subjects do not change: consumers filter by tenant subject as today. | p1/05 |
| R38 | **The emitter can only name a node in its transaction's reach.** `Emitter` takes the event's node with the payload and checks it with the E1 probe in the write's transaction (03 R7); a root binding passes any node of its tenant. A node outside reach is `EmitError::OutOfReach`, a defect (`500 INTERNAL_ERROR`, logged). The record pipeline passes the written row's node. | DC 3 |
| R39 | **Consumers that start node work bind the event's node.** `flow_records` and `flow_events` start runs with `NodeContext::narrowed(root-labelled tx, orgNodeId, …)`: the consumer's transaction is root-labelled (system work), and it can narrow to any node. A consumer that only maintains platform state (the search indexer, the audit writer, the module fan-out, `kn-module-<installId>` deliveries, realtime) keeps its root label (R65), and slice 05 owns search and realtime (A1). An event whose `orgNodeId` names a node that no longer exists is acked and counted (`kn.flow_record_events{outcome="node-deleted"}`), with no run. | 03 R38 |
| R40 | **Module deliveries name the node.** `event-delivery.v1`'s `event` gains `orgNodeId`. A module subscribed to record events still receives every event of the tenant, as its install principal (a root assignment, DC 8) may read them all. The module SDK exposes the node (R47) so a module can act at it. | p4/05 |
| R41 | **Realtime messages are unchanged.** They carry no record data (p2/02). Slice 05 decides what a non-root socket receives (A1). | p2/02 |
| R42 | **Outbound webhooks do not exist** and this slice adds none. | — |

### Modules

| # | Rule | Reference |
|---|---|---|
| R43 | **Call claims carry the binding.** `kn_jose::call::Caller` and the `caller` member of `module-call-assertion.v1` gain `nid` and `aid` (both optional strings, absent for a caller with no binding, such as a guest). Core fills them from the request's binding on a route call and a port call, and from the run's context on a root run's module task (R20). A delivery and a job have no caller (as today). The claim stays information for the module: the module may scope its own state by it (R46), and core decides nothing from a module's copy (R50 reads the assertion core signed itself). Both the schema and `Caller` refuse unknown members, so the kn-sdk-rust release that accepts `nid` and `aid` ships before core sends them, and out-of-tree modules (kn-billing) move to that SDK tag in the same rollout; nothing runs in production, so no compatibility shim is kept. | 02 R25; p4/02 |
| R44 | **A module route declares its tree scope.** `module-routes.v1` routes gain `tree`: `reach`, `self`, `root-only` or `public`. Absent means `root-only`. `public` needs `auth: public`. The registry's derived route `module.<id>.<key>` carries it, and the tenant document's `moduleRoutes` serves it to the edge. An out-of-tree module (one with no operations in kn-protocol) may declare only `self`, `root-only` or `public`: `reach` needs its owner in `enforcingOwners` (04 C3), which only a reviewed in-tree module joins, so `reach` in a fetched version is `ROUTES` with constraint `treeReachNotEnforced`. | 04 §4, C3 |
| R45 | **The gates read a module route's own scope when the table has none.** Slice 04's edge guard and core's tree gate (04 R12, R14) look the route up in `tree-operations.json` first. For an owner `module:<id>` with no entry there (an out-of-tree module), they read the matched route's `tree` from the registry. A route with no `tree` stays refused to a non-root binding (`403 ORG_NODE_NOT_ENFORCED`). | 04 R12, R14 |
| R46 | **`self` needs the module to act as the caller, and scopes the module's own state to the caller.** In a fetched or registered version, a route whose `tree` is `self` (or `reach`, for an in-tree module) must say `actsFor: caller`, otherwise `ROUTES` with constraint `treeNeedsActsFor`. Every core call the module makes for that route then uses the delegated token core minted for the caller, bound to the caller's assignment (02 R18), so core enforces the reach. The tag is also the module's promise to serve its own stored data only for that caller (`self`) at the caller's node (`Caller::node()`, R47): the install consent lists each route opened below the root (`kind: route`, `tree`) and says "this module serves its own data on this route to people bound below the root, scoped by the module". An upgrade that opens a route below the root, or moves it from `self` to `reach`, is a widening (p4/06 C6) and needs consent. **Amended by p5/01 C22–C28 (2026-12-13, Craig):** a `self` route may also declare `principal: true` (an `http` acting route without `oauthResource`). Its call then also carries the install's principal token (`Kn-Principal-Token`, bound by `pth`), which the module reaches only through `RouteCall::principal()`. That token holds the principal's root assignment (DC 8) and its full service grants, and core does not narrow it to the caller. The module uses it only for its own state, filters every row it reads with it by `Caller::node()` (or the caller) before it answers or decides, and keeps every read or write of the caller's data on the delegated token (p5/01 C26). The consent of such a route adds p5/01 C23's disclosure, and gaining `principal` widens. | 02 R18; 04 C3; p4/06 C6; p5/01 C22–C28 |
| R47 | **The module SDK exposes the node.** `kn-module`'s `CallContext::caller()` returns a `Caller` with `node()` and `assignment()`. `RecordEvent` gains `org_node_id`, and `PlatformClient::publish` takes an optional `org_node`. | — |
| R48 | **A module publishes at a node it names, or the root.** `POST /api/module-events` gains an optional `orgNode` relationship. The install principal holds a root assignment, so any node of the tenant passes R38. Absent means the root. | p4/05 |
| R49 | **Module jobs, deliveries, ports and direct action calls stay at the root.** They act as the install principal (a root assignment, DC 8). `module-actions` and `module-action-calls` stay `root-only`, now without `until`, with the reason "the module acts as its install principal; a caller below the root would reach the whole tenant through it". (§5 Q4, decided.) | DC 8; p5/16 |

### kn-files and kn-mcp

| # | Rule | Reference |
|---|---|---|
| R50 | **kn-files' parent check decides at the caller's binding.** 03 R39 already decides `POST /internal/modules/record-access` in a `TenantTx` bound at the forwarded assertion's `nid`. This slice adds the assignment: `run_identity` reads the actor at the assertion's `aid` (R43) instead of `Bound::Root`, so a user with two assignments is judged by the profile of the one the call is bound to. A record outside the caller's reach is not found: kn-files answers `404` for its attachments. A `/jobs/…` call (`exists` only) and a `/ports/…` call act as the install principal at the root, as today. | p6/04 C6; 03 R39 |
| R51 | **An attachment inherits its record's node, with no column of its own.** Every attachment operation checks its parent record through R50 before it reads or writes a row (p6/04): `listAttachments` needs `filter[collection]` and `filter[record]`, and a read by id checks the row's parent. A record's move moves its attachments' reach with no write. `files.attachment` is a 03 R12 exception in kn-files with that reason. kn-files' own transactions stay root-labelled (03 R38). | p6/04 |
| R52 | **A download link is issued only in reach and lives no longer than today.** `createAttachmentDownloadLink` checks the parent at the caller's binding (R50). The presigned link it returns is a bearer URL bound to the key, method, headers and expiry only (p6/04), so a link issued before a cutoff stays usable for its lifetime (`files.download-url-ttl-seconds`, default 60). | p6/04 |
| R53 | **kn-files opens below the root.** `modules/kn-files.yaml` operations are tagged `reach`, and `module:kn-files` joins `tree-state.json`'s `enforcingOwners` (04 R5). | 04 R5 |
| R54 | **kn-mcp acts only through the caller's binding.** Every core call kn-mcp makes uses the per-call delegated token, bound to the caller's assignment (02 R18), so core enforces reach on each tool. `tools/list` leaves out each tool whose core operation is not `reach` or `self` for a non-root caller, and each tool that needs a catalog read the caller is refused. kn-mcp reads `nid` from the route call's `Caller` (R43): a non-root binding is one whose `nid` is not the tenant id. It reads the scopes from `generated/tree-operations.json`, embedded through a link (rule 9). A `tools/call` of a left-out tool is the JSON-RPC error kn-mcp gives an unknown tool. kn-mcp's catalog reads `collection-definitions` and `_search` stay `root-only` until slice 05 (04's table): until then, a non-root caller's `tools/list` holds only the tools that need no catalog read, and the record tools appear once 05 opens the catalog (A5). | 02 R18; p5/14; 04 |
| R55 | **kn-mcp opens below the root.** `modules/kn-mcp.yaml` operations and the `mcp` route are tagged `reach`, and kn-mcp's owner joins `enforcingOwners`. | 04 R5 |
| R67 | **Delegated callers do not administer nodes.** A delegated (kn-mcp) request bound below the root stays refused on every node-administration operation (07 R31's `403 FORBIDDEN`, `meta.reason` `delegated`), reads included; this slice makes 07's interim refusal permanent. `MANAGE_USERS` and `MANAGE_ORG_TREE` are not `delegationGrantable` (p5/01 C2), so writes were never open, and a read of the directory through an agent is administration the person can do in the app. R54 already leaves these `subtree-admin` operations out of kn-mcp's tool list. Opening them to agents is a later slice, on a provider's ask. | 07 R31, A4; p5/01 C2 |

### The audit log and spans

| # | Rule | Reference |
|---|---|---|
| R56 | **Every audit event names the actor's node.** `kn_audit::Actor` gains `org_node` and `org_assignment` (the actor's bound node and assignment; the root and `null` for system work). `audit_event` gains `actor_org_node_id uuid NOT NULL` (backfill: the root) and `actor_org_assignment_id uuid NULL`. `audit-events` serves them as the relationships `actorOrgNode` and `actorOrgAssignment` and filters on `actorOrgNode` (`filter[actorOrgNode][eq]=`). The names avoid 03 R16's `orgNode`, the system field for a row's own node. | DC 3; 03 R16 |
| R57 | **An ancestor read is audited.** A read request whose binding is at node N and that returns at least one row whose node is strictly below N enqueues one `records.ancestor-read` event, before the answer is sent. A binding at the root counts like any other: a provider reading a customer's rows is the case README decision Q2 is about. It covers 03's record list, get and `include`, R54's `list_records` and `get_record` through them, slice 05's `_search` hits and record `_history` (A1), and the reads this slice opens on tree-scoped tables: `flow-runs` (and steps), `bulk-jobs` (and results), `approval-requests`, `approval-assignments`, `documents` (and a download), and kn-files through R50's parent check. A row read through `treeReads: down-and-up` from an ancestor of N does not count, nor does a read that returns only rows at N. `details`: `{collection, nodes (the distinct node ids, sorted, at most `audit.ancestor-reads.max-nodes`, default 20), nodeCount (all distinct nodes), rowCount (the rows strictly below N)}`. | README Q2 |
| R58 | **The ancestor-read audit fails closed and is one function.** `core_authz::audit::ancestor_read(tx, binding, collection, rows)` enqueues the event in its own write transaction (an audit enqueue needs a `TenantTx` write, p2/11). A refused enqueue fails the read with the audit's answer (`503`, or `429 AUDIT_LIMIT_EXCEEDED` with `Retry-After`). Slice 05's read surfaces call the same function (A1). | p2/11 |
| R59 | **The tenant setting `audit.ancestor-reads` turns it off.** `on` (default) or `off`. Its definition allows the `tenant` scope only (no `org-node` or `profile` value, 08 R1, R9), is protected and admin-only, and a change is audited (`setting-value.*`, p2/11). `off` skips R57. `audit.ancestor-reads.max-nodes` is a platform setting (1–100). (§5 Q3, decided.) | §5 Q3; 08 R1 |
| R60 | **The audit log stays at the root.** `audit-events` keeps `treeScope: root`: a non-root caller is refused (03 R36). A run's, a job's and a module call's own reads do not write `records.ancestor-read`: they are audited by the work they belong to (`flow-run.*`, `bulk-job.*`); a person reading their output later is audited by R57. | 03 R36 |
| R61 | **Read audits keep their node.** `file`, `document` and vault read audits (p2/11) take R56's node like every other event. | p2/11 |
| R62 | **Spans carry `kn.org_node.id`.** `kn_telemetry::tenant::record` takes the node with the tenant and stamps `kn.org_node.id` at the same points as `kn.tenant.id` (p5/17 C5). The attribute's literal is written only in `tenant.rs` (the CI guard covers both). | p5/17 C5 |

### Node delete and root bindings

| # | Rule | Reference |
|---|---|---|
| R63 | **Unfinished work blocks a node's delete.** 03 R30's delete guard also counts unfinished flow runs (not `SUCCEEDED`, `FAILED` or `CANCELLED`) and unfinished bulk jobs at the node: `409 IN_USE` with dependants `flow-runs` and `bulk-jobs`. Finished runs, approvals, documents, plans and audit rows do not block it. They keep the node id with no foreign key, and node ids are never reused (01). | 03 R30 |
| R64 | **Queued work at a deleted node ends.** A `job_queue` row or a delivery that raced the delete fails R3 (a) at its next hop: `node-deleted` (R4). | — |
| R65 | **The root-binding list shrinks.** In kn-core's `ROOT_BINDINGS` (03 R38), `flow runs` becomes `NodeBinding::node` call sites with their reasons. New label: `fan-out` (R23). Labels that stay, each with its reason: the `flow_records` and `flow_events` consumers (they narrow, R39), the search indexer, the audit writer, the module fan-out and deliveries, module-task completion, record access's `/jobs` and `/ports` calls (R50), the outbox relay, migrate steps, the guest routes, `signed_in`, and kn-files' and kn-identity's own tables. `job-claim` is a `PlatformTx` label, unchanged. kn-jobs' and kn-audit's lists are updated the same way. | 03 R38 |

### Surface tags

| # | Rule | Reference |
|---|---|---|
| R66 | **The `until: p9/06` operations open.** In kn-protocol, slice 04's `root-only until: p9/06` operations take these tags, and `p9/06` leaves `tree-state.json`'s `pendingSlices`: <br>• `reach`: `core/flow-runs.yaml` (all, `aggregateFlowRuns` included, A2), `approvals.yaml` (all), `bulk-jobs.yaml` (all, `GET /api/bulk-jobs` included), `documents.yaml` (all but `document-previews`, which stays `root-only`), `modules/kn-files.yaml` (all), `modules/kn-mcp.yaml` (all); <br>• `self`: `launchable-flows.yaml`, `agent-views.yaml`, `operation-plans.yaml`; <br>• `root-only` without `until`, with the reason R49 gives: `module-actions.yaml`, `module-action-calls.yaml`. <br>`enforcingOwners` gains `module:kn-files` and `module:kn-mcp` in the same PR (R53, R55). | 04 R4, R5 |

## 3. Deliberate changes

### What already exists, and is reused

| Piece | Where | Used here for |
|---|---|---|
| `NodeBinding`, the reach policies, `tree_policies`, the catalog check | slice 03 (kn-db, kn-core) | R1, R9, R26, R30, R32 |
| The live-assignment rule, the access cutoffs, `effectively_suspended` | slices 01, 02 (`core_org_tree::closure`, `core_identity_data::assignments`) | R3 |
| The delegated token bound to the source assignment | 02 R18 (`module_routes.rs`, `Delegation.assignment`) | R46, R54 |
| The tag table, `tree-state.json`, the gates | slice 04 | R45, R53, R55, R66 |
| `RecordGate::run_identity`, the one run identity constructor | p3/06 (`core-authz/src/records.rs`) | R18, R31, R50 |
| `RunAsCovered`, `RetryCovered` | p3/06 C17, p3/03 C13 (`core-authz/src/run_as.rs`) | R15 |
| The record lock (`RECORD_LOCKED`) | p3/11 (`core-approvals` `lock`) | R27 |
| The audit queue and its fail-closed answers | p2/11 | R56–R58 |

### Changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **One carrying rule for every hop.** Work stores `(node, assignment, boundAt)` and re-derives reach per transaction, instead of each kind inventing its own scope. | no | One rule is checked once (R3) and tested once per kind. A stored reach (a list of ids) would go stale on a move (01 C3) and could be forged in a payload. |
| C2 | **Narrow-only enqueue as a type.** `NodeContext` has three constructors and no other (R2). | no | Makes "no hop widens reach" a compile-time fact, as 03 did for `TenantTx` without a node. |
| C3 | **A hop that fails ends the work.** No retry, no revival on resume (R4). | yes: `Flow.OrgContextEnded`, `ORG_CONTEXT_ENDED` | 02 made credential cutoffs durable for the same reason: a suspend is an incident response, and work that wakes up after a resume would act on a decision made before the suspend. A retry is an explicit new act (R5). |
| C4 | **`runAs` acts through its user's nearest covering assignment** (R14), and `RunAsCovered` checks every assignment profile (R15). | yes: `Flow.RunAsOutOfReach`, the stricter `runAsNotPermitted` | DC 11: `runAs` cannot leave the definer's reach. Taking the user's own nearest assignment also means the run's profile is the one an admin gave that user at that node, not the root profile. |
| C5 | **`runAt: root`** for flows that must see the whole tree (R16). | yes | Without it, a tenant-wide automation (a rollup across customers) would have to be a fan-out or would lose its reach on the first non-root write. |
| C6 | **Schedule fan-out** as data on the schedule (`fanOut.nodeType`), not a flow loop over nodes (R22–R25). | yes | Rule 1: per-node work is metadata. One run per node keeps each run's reach to its node; a flow that loops over nodes would need the root's reach for all of them. |
| C7 | **Approvals at the record's node** (R26–R29); the record cannot move while pending (R27). | yes | The approval holds the record's data in its fields; its readers must be the record's readers. Pinning the node keeps one node per request. |
| C8 | **The envelope's `orgNodeId`, required, null only for platform events** (R36). | yes (event consumers, modules) | Slice 05's realtime and search filters and R39's run starts need the node without reading the record back. Required, so no producer forgets it. |
| C9 | **Module routes declare `tree`; `self` needs `actsFor: caller`; `reach` only for in-tree modules** (R44–R46). | yes (module authors) | 04 §4 left out-of-tree modules refused below the root. A module that acts as itself holds a root assignment, so only routes whose core calls carry the caller's binding are safe to open. |
| C10 | **kn-files decides at the binding, with no node column** (R50, R51). | yes | An attachment's readers are exactly its record's readers. A column would need a second write on every record move and could drift. |
| C11 | **kn-mcp hides tools it cannot run below the root** (R54). | yes | Showing an agent a tool that always answers `403` wastes its turns. Core still enforces: the list is a convenience, not the check. |
| C12 | **The audit log's node and the ancestor-read event** (R56–R59), the root included (R57). | yes | README Q2 decided ancestor reads are audited from slice 06. One event per request (not per row) bounds the volume; failing closed matches every other audited read (p2/11). |
| C13 | **Unfinished work blocks a node delete; history does not** (R63). | yes: `409 IN_USE` dependants | A delete under a running flow would end it mid-step. History rows must survive the node they name. |
| C14 | **No module task in a run below the root** (R20). | yes: `Flow.ModuleTaskAtNode` | A module task acts as the install principal (a root assignment). Running it from a node would widen exactly as a direct call would (R49). |
| C15 | **`boundAt` is the enqueuing transaction's check time, not the credential's `iat`** (R2). | no | Core never sees `iat` (02 R26). Checking the context in the enqueuing transaction and stamping the check's time closes the race with a suspend without a new assertion claim: a suspend after the check stamps a later cutoff. |

## 4. Not ported / not in this slice

| What | Why | Where |
|---|---|---|
| Realtime, `_search`, records' `_aggregate`/`_history`, metrics, list views, exports below the root | slice 05 (A1); it calls R58's function | 05 |
| Node admins writing flows, schedules, approval processes or templates | slice 07 decides node admins' config writes | 07 |
| A node admin's view of the audit log | `audit-events` stays `root` (R60) | 07 / 13 |
| A webhook bound at a custom host's node | slice 10 (`hnid`, A4) | 10 |
| Direct module action calls and flow module tasks below the root | §5 Q4, decided | later, on a module's ask |
| Delegated (kn-mcp) node administration | R67: refused below the root (07 A4) | a later slice, on a provider's ask |
| `reach` routes of out-of-tree modules | a module's own state is scoped only by the module (04 C3); `self` is open (R44) | when a module asks, with a reviewed check |
| Module jobs and deliveries per node | they act as the install principal (DC 8); a module acts at a node by naming it (R47, R48) | — |
| Outbound webhooks | none exist | — |
| Auditing a run's or a job's own reads | R60: the run's events cover them | — |
| Per-node quotas on runs, jobs and deliveries | slice 11 reads R1's node to meter them | 11 |
| A subtree suspend or offboard that cancels work | slice 12; until then R3 ends the work at its next hop | 12 |

## 5. Questions for Craig

Product calls only, each with a recommendation. All four are decided as recommended: Craig,
2026-12-13, "Accept all four".

**Q1. Should work queued at a node end for good when its node is suspended, or when its actor no
longer covers the node?** Today a flow run waits until its signal or timeout, then continues. A
suspend is usually an incident response or an unpaid account. Ending the work matches 02's
durable cutoffs: a resume does not revive old tokens, and it would not revive old work either. The
other option is to hold the work and continue it after a resume. That needs a parked state, a
sweep and a rule for how long to hold, and it acts later on a decision made before the suspend.
**Recommendation:** end it (`Flow.OrgContextEnded`, R4). An admin can retry a run after the resume
(R5), and the retry is a new act. ✅ **Decided as recommended** (Craig, 2026-12-13): work queued at
a node ends for good on a suspend or a lapsed actor, with `Flow.OrgContextEnded`; a retry after the
resume is a new act.

**Q2. May a record-, event-, webhook- or schedule-triggered flow run at the root when its trigger
happens below it?** A provider wants some automations to see across customers: a rollup, a
notification to the provider's own staff. Without this option, a flow runs at the trigger's node
and sees only that subtree. **Recommendation:** yes, opt in per flow (`runAt: root`, R16). It
needs `runAs` with a live root assignment, so the flow acts as a named root user whose grant the
writer covers (R15). The default stays the trigger's node. ✅ **Decided as recommended** (Craig,
2026-12-13): a flow may opt in to `runAt: root` only with `runAs` set to a user with a live root
assignment; the default stays the trigger's node.

**Q3. What should be audited as an ancestor read, and should it be on by default?** README Q2
decided ancestor reads are audited. The scope options are: one event per row, one per request, or
one per session; and whether a read at the root counts. **Recommendation:** one event per read
request that returns rows strictly below the caller's node, the root included (R57), with at most
`audit.ancestor-reads.max-nodes` (20) node ids in it. Keep it on by default with a tenant setting to
turn it off (R59), and fail closed like every audited read (R58). A provider reading its customers'
data from the root is the case the tenant wants on record; one event per request bounds the
volume. The cost: every root list that returns rows below the root writes an audit row, so a busy
provider admin writes one per page. ✅ **Decided as recommended** (Craig, 2026-12-13): one event per
read request that returns rows strictly below the caller's node, the root included, with at most
`audit.ancestor-reads.max-nodes` (20) node ids; on by default, a tenant setting turns it off, and it
fails closed.

**Q4. Should direct module action calls, and module tasks in flows, stay root-only through Phase
9?** The module runs the action as its install principal, which holds a root assignment, so a
caller below the root, or a run at a node, would act on the whole tenant through it. Opening it
safely needs actions that run with a delegated token (as `actsFor: caller` routes do). No module asks for that today. **Recommendation:** keep
`module-actions` and `module-action-calls` `root-only` (R49), fail a module task in a run below the
root (R20), and open both when a module needs them, in its own slice. ✅ **Decided as recommended**
(Craig, 2026-12-13): `module-actions` and `module-action-calls` stay `root-only`, and a module task
in a run below the root fails.

## 6. Test map

DB tests run against a real Postgres (kn-core's `*_it` targets); cases are `acceptance/org-tree/`,
tagged `forSlice('p9/06')`.

| Rule | Test | Where |
|---|---|---|
| R1 | kn-jobs `tests::context::job_stores_node_not_reach` (the payload and row hold no id list); kn-core `scan::no_reach_in_payloads` (no `Vec<Uuid>` of nodes in a queue payload, wake or outbox payload type) | kn-sdk-rust, kn-core unit |
| R2 | kn-jobs `tests::context::narrowed_outside_reach_is_refused`, `bound_takes_the_transactions_binding`, `bound_refuses_a_suspended_context`, `system_binds_root`; trybuild `tests/ui/fail/context_without_constructor.rs`; kn-core DB `org_tree_it::hop::suspend_between_edge_and_enqueue_ends_the_work` (a suspend committed after the request's check and before the next hop) | kn-sdk-rust DB + compile; DB |
| R3 | kn-core DB `org_tree_it::hop::{deleted_node, suspended_node, suspended_ancestor, cutoff_after_resume, assignment_suspended, assignment_deleted, user_inactive, moved_out_of_reach, moved_within_reach_passes, system_work_checks_only_existence}`; cases `flows.spec.ts` "a waiting run at a suspended node ends and stays ended", "a run whose actor no longer covers its node ends" | DB; black-box |
| R4 | case `flows.spec.ts` "a waiting run at a suspended node ends and stays ended"; kn-core DB `records_it::flow_runs::org_context_ended_closes_waits`, `org_context_ended_is_not_catchable` (a `States.ALL` catch does not run), `job_dead_with_reason`, `audit_names_the_reason` | black-box; DB |
| R5 | kn-core DB `records_it::flow_runs::retry_takes_a_new_bound_at`, `retry_after_resume_runs`, `authz_it::run_as::retry_covers_the_runs_assignment`; kn-jobs DB `tests::dead::replay_keeps_the_context`; kn-outbox DB `tests::dead::replay_keeps_the_node` | DB |
| R6 | kn-jobs `tests::schema::queue_and_dead_have_node_columns`, `assignment_or_root_check`; `enqueue` has no overload without a context (trybuild) | kn-sdk-rust |
| R7 | kn-jobs DB `tests::worker::binds_the_stored_node`, `hop_check_before_handler`, `every_worker_transaction_binds_the_node`, `job_db_opens_only_bound_transactions`; kn-core `scan::root_bindings` (handler root labels) | kn-sdk-rust DB; unit |
| R8 | kn-core `scan::root_bindings` (each system kind's label listed); `catalog_follows_conventions` (the exception's reason) | kn-core unit |
| R9 | kn-core `catalog_follows_conventions` (`flow_run`, `flow_run_step`, `flow_signal` policies equal `tree_policies(node, down)`); kn-db `tests::tree_policies_sql_matches_rust`; case `flows.spec.ts` "runs are listed in reach" | DB; black-box |
| R10 | case `flows.spec.ts` "a launch at a node runs there and reads its subtree" | black-box |
| R11 | case `flows.spec.ts` "a record-triggered run runs at the record's node"; kn-core DB `records_it::flow_records::moved_record_triggers_at_its_new_node`, `writer_assignment_and_bound_at_are_carried`, `null_assignment_routes_to_run_as`, `start_state_reads_at_the_runs_assignment` | black-box; DB |
| R12 | kn-core DB `records_it::flow_events::run_at_the_events_node`, `platform_event_starts_nothing` | DB |
| R13 | kn-core DB `records_it::webhooks::run_at_the_root`, `custom_host_does_not_choose_the_node` | DB |
| R14 | kn-core DB `records_it::flow_runs::run_as_takes_the_nearest_covering_assignment`, `run_as_without_cover_is_out_of_reach`, `run_as_assignment_the_grantor_does_not_cover_is_out_of_reach`; case `flows.spec.ts` "fan-out skips a node runAs does not cover" | DB; black-box |
| R15 | kn-core DB `authz_it::run_as::covers_every_assignment_profile` | DB |
| R16 | case `flows.spec.ts` "a root-run flow needs runAs at the root"; kn-core DB `records_it::flow_runs::run_at_root_reads_the_tree` | black-box; DB |
| R17 | kn-core DB `records_it::flow_runs::children_keep_the_parent_context`, `insert_takes_no_context_from_input` | DB |
| R18 | cases `flows.spec.ts` "a launched run does not reach a sibling's or an ancestor's record", "down-and-up holds inside a run", "a run below the root cannot read a root collection"; kn-core `core_authz::records::tests::run_identity_reads_the_bound_assignment`, DB `records_it::flow_runs::step_context_mismatch_ends_the_run`, `platform_writer_tools_write_at_the_runs_node` | black-box; unit; DB |
| R19 | case `flows.spec.ts` "a signal outside reach finds no run"; kn-core DB `records_it::flow_runs::waits::resume_checks_the_context` | black-box; DB |
| R20 | kn-core DB `records_it::flow_runs::module_task_at_a_node_fails_before_the_call` (the recording module receives nothing), `authz_it::module_installs::action_calls::root_task_claims_carry_the_runs_binding` | DB |
| R21 | case `flows.spec.ts` "a root schedule needs runAs at the root", "a scheduled flow fans out to each node of a type" (no root assignment needed with `fanOut`) | black-box |
| R22 | kn-core DB `records_it::scheduled_jobs::fan_out_rules` (`rootTypeNotAllowed`, `fanOutNotSupported`, `409 IN_USE` on the type's delete) | DB |
| R23 | cases `flows.spec.ts` "a scheduled flow fans out to each node of a type", "fan-out skips a suspended node"; kn-core DB `records_it::scheduled_jobs::fan_out_batches_commit_the_cursor`, `fan_out_job_run_is_not_detached`, `fan_out_overlap_skip` | black-box; DB |
| R24 | kn-core DB `records_it::scheduled_jobs::fan_out_retry_starts_no_duplicate` | DB |
| R25 | case `flows.spec.ts` "a scheduled flow fans out to each node of a type" (the output's counts) | black-box |
| R26 | kn-core `catalog_follows_conventions`; case `async-surfaces.spec.ts` "an approval request sits at its record's node" | unit; black-box |
| R27 | case `async-surfaces.spec.ts` "a pending request's record cannot move"; kn-core DB `authz_it::approvals::pending_record_cannot_move` (a platform writer and an `ADMIN_ONLY` owner-exempt writer too) | black-box; DB |
| R28 | kn-core DB `authz_it::approvals::approver_outside_the_node_is_unavailable` | DB |
| R29 | case `async-surfaces.spec.ts` "an approval request sits at its record's node" (a sibling approver gets `404`, an ancestor decides) | black-box |
| R30 | case `async-surfaces.spec.ts` "bulk jobs are listed in reach" | black-box |
| R31 | case `async-surfaces.spec.ts` "a bulk job at a node cannot touch a sibling's record"; kn-core DB `authz_it::bulk_jobs::batch_checks_the_context` | black-box; DB |
| R32 | kn-core DB `authz_it::documents::document_sits_at_the_records_node`, `flow_tool_reads_at_the_runs_node` | DB |
| R33 | case `async-surfaces.spec.ts` "launchable flows, agent views and operation plans open as self" (a plan drafted at the root is not listed from A1); kn-core DB `plans_it::another_binding_is_plan_mismatch`, `node_binding_lists_only_own_plans` | black-box; DB |
| R34 | case `async-surfaces.spec.ts` "launchable flows, agent views and operation plans open as self" | black-box |
| R35 | case `tagging.spec.ts` "the open operations are exactly the expected set" (its `OPEN` list gains R66's operations and no config write, in the implementation PR) | black-box |
| R36 | kn-protocol envelope schema vectors (`orgNodeId` required, null iff `tenantId` null, key order); kn-sdk-rust `kn_nats::envelope::tests::org_node_round_trips`; kn-core DB `outbox_it::record_event_names_the_records_node`, `delete_names_the_old_node`, `move_carries_previous_node`; kn-identity, kn-notify, kn-files `outbox::tests::events_name_the_actors_node` | protocol; unit; DB |
| R37 | kn-outbox DB `tests::relay::sets_org_node_header`; migration test `outbox_backfills_root`; kn-nats `consumer::tests::org_node_header_mismatch_is_refused` | DB; unit |
| R38 | kn-core DB `outbox_it::emitter_refuses_a_node_out_of_reach` | DB |
| R39 | kn-core DB `records_it::flow_records::deleted_node_is_acked_and_counted` | DB |
| R40 | kn-core DB `authz_it::module_installs::deliveries::event_names_the_node`; kn-protocol `event-delivery.v1` vectors | DB; protocol |
| R41 | `realtime::it::run_realtime_stays_admin_only` (unchanged) | DB |
| R42 | — (nothing to test: no outbound webhooks) | — |
| R43 | kn-jose `call::tests::caller_carries_nid_and_aid`; kn-protocol `module-call-assertion.v1` vectors; kn-core DB `modules_it::route_calls::caller_claim_names_the_binding` | unit; protocol; DB |
| R44 | kn-sdk-rust `kn_routes::module::tests::tree_member` (absent is `root-only`, `public` needs `auth: public`); kn-core `core_modules::package::tests::out_of_tree_reach_is_refused` | unit |
| R45 | kn-edge `tree_guard::tests::module_route_scope_from_the_registry`, `no_tree_is_refused`; kn-core `core_authz::tree_gate::tests::module_route_without_entry_reads_the_registry` | unit |
| R46 | kn-core `core_modules::package::tests::tree_needs_acts_for`, `core_modules::plan::tests::opening_a_route_below_the_root_widens`, `core_modules::contributors::routes::tests::below_root_route_is_disclosed`; the `principal` exception: p5/01 §6 → The amendment (C22–C28) | unit |
| R47 | kn-sdk-rust `kn_module::tests::caller_exposes_the_node`, `record_event_has_org_node` | unit |
| R48 | kn-core DB `authz_it::module_installs::publish::names_the_node` | DB |
| R49 | case `async-surfaces.spec.ts` "module action calls stay root-only below the root"; `tagging.spec.ts` "every root-only operation is refused off the root" (reads the table) | black-box |
| R50 | case `files-mcp.spec.ts` "attachments follow their record's reach"; kn-core DB `authz_it::record_access::decides_at_the_assertions_binding` | black-box; DB |
| R51 | case `files-mcp.spec.ts` "attachments follow their record's reach" (a moved record's attachment follows it) | black-box |
| R52 | case `files-mcp.spec.ts` "a download link is refused outside reach" | black-box |
| R53 | kn-protocol `jsonapi-lint › tree › reach on an owner that does not enforce fails` (kn-files passes once listed) | protocol |
| R54 | case `files-mcp.spec.ts` "kn-mcp's tool list below the root leaves out root-only tools", "kn-mcp list_records below the root returns only the subtree" (needs `p9/05` too); kn-mcp `tools::tests::left_out_below_the_root`, `catalog_refusal_leaves_out_record_tools` | black-box; unit |
| R55 | as R53 | protocol |
| R56 | case `audit.spec.ts` "an audit event names the actor's node"; kn-audit `tests::actor_carries_the_node` | black-box; unit |
| R57 | cases `audit.spec.ts` "an ancestor read is audited", "a read at the root of a customer's rows is audited", "a read of one's own node is not audited"; kn-core DB `audit_it::ancestor_read::{down_and_up_ancestor_rows_do_not_count, include_counts, node_list_is_capped, flow_run_and_bulk_reads_count}` | black-box; DB |
| R58 | kn-core DB `audit_it::ancestor_read::closed_lane_fails_the_read`, `member_limit_is_429` | DB |
| R59 | case `audit.spec.ts` "the tenant can turn ancestor-read audits off"; kn-core `tests::ancestor_reads_setting_is_tenant_scope_only` | black-box; unit |
| R60 | case `audit.spec.ts` "audit events stay at the root" | black-box |
| R61 | kn-core DB `audit_it::file_read_audit_has_the_node` | DB |
| R62 | kn-telemetry `tenant::tests::stamps_org_node`; the CI guard on the attribute literal | unit |
| R63 | case `flows.spec.ts` "a waiting run at a suspended node ends and stays ended" (its node's delete is `409 IN_USE` naming `flow-runs` while the run waits); kn-core DB `org_tree_it::delete::unfinished_run_blocks`, `finished_run_does_not_block` | black-box; DB |
| R64 | kn-core DB `org_tree_it::hop::queued_job_after_delete_ends` | DB |
| R65 | `scan::root_bindings` in kn-core, kn-jobs, kn-audit (updated lists) | unit |
| R66 | kn-protocol lint (no `until: p9/06` left once `p9/06` leaves `pendingSlices`); case `tagging.spec.ts` "the open operations are exactly the expected set": the implementation PR adds R66's `reach` and `self` operations to its `OPEN` list in the same change that retags them, since the case reads the generated table | protocol; black-box |
| R67 | kn-core `core_authz::node_admin::tests::delegated_below_the_root_is_refused` (07 R31's test, its `until slice 06` note removed); kn-mcp `tools::tests::subtree_admin_tools_left_out` | unit |
| C1–C15 | covered by the rules they cite | — |

**As built (2026-12-13).** The implementation PR keeps the black-box cases above as named (the
30 `forSlice('p9/06')` cases). Its DB and unit tests sit where the code is, and some are merged
or renamed: R3, R2 (`narrowed`), R22 and R63 are kn-core DB `org_tree_it::hop::{each_check_names_its_reason,
cutoff_after_resume, system_work_checks_only_existence, narrowed_stays_in_reach,
unfinished_run_blocks (finished_run_does_not_block is its second half), fan_out_type_is_in_use}`;
R11 is `authz_it::record_triggers::{moved_record_triggers_at_its_new_node,
writer_assignment_and_bound_at_are_carried, null_assignment_routes_to_run_as}`; R36–R38 are
`records_it::outbox_it::{record_event_names_the_records_node, delete_names_the_old_node,
move_carries_previous_node, emitter_refuses_a_node_out_of_reach}`; R9's policies are checked by
`schema::tests::{catalog_follows_conventions, no_admin_bypass_policy}`; R15 is
`authz_it::run_as::covers_every_assignment_profile`; R11 and R18's run identity (an assignment
acts at its own node and below, never elsewhere) are `authz_it::documents::{flow_tool_reads_at_the_runs_node,
flow_tool_acts_through_a_covering_assignment, record_tool_below_the_root_is_refused_a_root_collection}`
(the record entry's tool and bulk path runs 03 R36's `refused_off_root` as the route does); R4 on a retry of an inactive actor's run is
`authz_it::documents::a_flow_generates_as_the_run_identity`. The DB tests this map
names for R1, R5–R7, R12–R14, R16, R17, R19, R20, R23, R24, R37's header, R57's flow and bulk
counts, R64 and R67 are not written yet: those rules are checked by the black-box cases of their rows, and the PR
lists them as follow-up. R14's run-time `not-covered` re-check (the grantor's cover against the
compiled bundle when a run starts) is not built: R15's save check compares the writer with
every assignment profile of the `runAs` user, and R14's `no-assignment` is enforced at run time. R28's
approver is judged through the assignment that covers the record's node (its profile and
permissions), not the root one, which an approver bound only below the root does not hold. R56: the
PAT routes bind the root, so `pat.created` names the minting owner's binding (the token's own node
and assignment) explicitly.

## 7. Contracts touched

| Kind | File |
|---|---|
| Changed | `kn-protocol/schemas/events/platform-event.v1.schema.json` (`orgNodeId`, required); `schemas/events/record-changed` payload (`actorOrgAssignment`, `actorBoundAt`, `previousOrgNodeId`); `schemas/modules/event-delivery.v1` (`event.orgNodeId`); `schemas/module/module-routes.v1.schema.json` (`tree`); `schemas/module/module-call-assertion.v1` (`caller.nid`, `caller.aid`, the description); `schemas/tree/tree-state.json` (`enforcingOwners` + `module:kn-files`, `module:kn-mcp`; `pendingSlices` − `p9/06`); `generated/tree-operations.json` (regenerated) |
| Changed | `openapi/core/flow-runs.yaml` (`orgNode`, `orgAssignment`; `Flow.OrgContextEnded`, `Flow.RunAsOutOfReach`, `Flow.ModuleTaskAtNode` in the flow error catalog), `scheduled-jobs` and `flows` config type schemas (`fanOut`, `runAt`), `job-types` (`fanOut`), `bulk-jobs.yaml` (`ORG_CONTEXT_ENDED`), `operation-plans.yaml` (`PLAN_MISMATCH` reason `binding`), `module-events.yaml` (`orgNode`), `audit-events` collection (`actorOrgNode`, `actorOrgAssignment`); `flow-runs`, `flow-run-steps`, `flow-signals`, `bulk-jobs`, `bulk-job-results`, `approval-requests`, `approval-assignments`, `documents` move to `treeScope: node`, every `until: p9/06` operation's `x-kn-tree` (R66) |
| Changed | `errors.yaml`: `ORG_CONTEXT_ENDED` (`403` on a request whose context ends during its enqueue, R2; also bulk `errorCode`); constraints `runAsNotAtRoot`, `runAsRequired`, `fanOutNotSupported`, `rootTypeNotAllowed`, `treeNeedsActsFor`, `treeReachNotEnforced`; `PLAN_MISMATCH.binding` |
| Changed | audit catalog: `records.ancestor-read`, `work.org-context-ended`; settings: `audit.ancestor-reads` (tenant scope only), `audit.ancestor-reads.max-nodes` (platform), `jobs.fan-out.batch-size` |
| SDK | kn-sdk-rust `kn-jobs` (`NodeContext`, `enqueue`), `kn-jobs` dead table and replay, `kn-outbox` (`org_node_id` on `outbox` and `outbox_dead`, header), `kn-nats` (`PlatformEvent.org_node_id`, the header verdict), `kn-jose` (`Caller.nid`, `aid`), `kn-module` (`Caller::node`, `RecordEvent.org_node_id`, `publish(org_node)`), `kn-audit` (`Actor.org_node`), `kn-telemetry` (`record` with the node), `kn-routes` (`tree` on module routes). An SDK release accepts `nid` and `aid` before core sends them; kn-billing moves to it in the same rollout (R43) |

## 8. Docs to update

- This status line; `specs/p9/README.md` row 06.
- `inventory/features.yaml`: `core.authz.org-reach` stays `planned` until slice 05 is built; its
  notes name slice 06's surfaces.
- kn-core `CLAUDE.md` (the p9/06 package-map row), `docs/flows.md` (→ The node of a run, Fan-out),
  `docs/events.md` (`orgNodeId`, `X-Org-Node-Id`), `docs/modules.md` (→ Module routes → Tree
  scope), `docs/authorization.md` (→ Work at a node), `docs/schema.md` (the new columns and
  exceptions), `docs/runbooks/jobs.md` (→ Work that ended at a node).
- kn-sdk-rust `CLAUDE.md` (kn-jobs' `NodeContext`; kn-module's node).
- kn-files and kn-mcp `CLAUDE.md` (decides at the binding; tools left out below the root).
- README → Departures: R65's remaining root labels.
- **New security paths** (`.github/security-paths.yaml`, each with spec p9/06 and its reason):
  - `kn-sdk-rust/crates/kn-jobs/src/` (the `NodeContext` constructors and the worker's binding;
    today only `sql/jobs.sql` is listed);
  - `kn-sdk-rust/crates/kn-outbox/src/` (the relay's node header; today only `sql/outbox.sql`);
  - `kn-sdk-rust/crates/kn-audit/src/` (the actor's node; today only `sql/pending.sql`);
  - `kn-core/crates/core-flow-runs/` (the run's context, `runAs` cover, step binding);
  - `kn-core/crates/core-jobs/` (schedules, fan-out, `runAs` at the root);
  - `kn-core/crates/kn-core/src/bulk_jobs.rs`, `bulk_jobs/` (already listed: no change);
  - `kn-core/crates/kn-core/src/flow_records.rs`, `flow_events.rs` (consumers that narrow);
  - `kn-core/crates/kn-core/src/audit_writer.rs`, `audit_writer/` (the node it stores);
  - `kn-core/crates/core-approvals/` (approvals at the record's node, the move lock, approver
    filtering; kn-core's `CLAUDE.md` calls it a security path, but the list does not hold it);
  - `kn-core/crates/kn-core/src/flow_runs.rs` (the launch binding, R10; the signal's run lookup,
    R19);
  - `kn-core/crates/core-outbox/` (R38's reach check in `Emitter`);
  - `kn-sdk-rust/crates/kn-nats/src/envelope.rs`, `consumer.rs` (the envelope's node and the
    header verdict);
  - `kn-core/crates/kn-core/src/module_fanout.rs`, `module_deliveries.rs` (R40);
  - `kn-protocol/schemas/module/module-routes.v1.schema.json` and
    `module-call-assertion.v1.schema.json` (`tree`, the caller's binding).
  Already listed and touched: `core-authz/`, `core-modules/`, `core-org-tree/`,
  `record_tools.rs`, `internal/`, `module_routes.rs`, `kn-jose/`, `kn-module/`,
  `kn-telemetry/src/tenant.rs`, `/kn-files/`, `/kn-mcp/crates/`, their kn-protocol packages.

## 9. Reviewer bot

Security slice: the reviewer bot reviewed this spec and its cases on the spec's PR (kn-dev#1042):
5 blockers, 19 should-fix, 15 nits. Every finding is accepted. Where the fix differs from the one
proposed, the row says why.

| Finding | Disposition |
|---|---|
| B1 the root's reads were not audited | Fixed: R57 counts a root binding; Q3 states the cost; new case "a read at the root of a customer's rows is audited"; C12. |
| B2 flow module tasks act at the root from a node | Fixed with the first option: R20 fails a `kind: module` task in a run below the root (`Flow.ModuleTaskAtNode`, not catchable); C14; Q4 covers both. A delegated token for tasks is the later opening Q4 names. |
| B3 operation plans as `self` serve every plan | Fixed: R33 serves only the caller's own plans of the binding below the root; `VIEW_SETUP`'s branch is root-only; the case checks it. |
| B4 dead jobs and dead outbox rows lose the node | Fixed: R5, R6, R37 put the columns on `job_queue_dead` and `outbox_dead`; `move_dead` and `dead_replay` keep them; tests in R5. |
| B5 `boundAt` from `iat` cannot be built | Fixed differently: R2 checks the context in the enqueuing transaction and stamps `boundAt` with that check's time, so a suspend after the check stamps a later cutoff and ends the work at its next hop; one before it is refused at enqueue (`ORG_CONTEXT_ENDED`). No new assertion claim is needed (C15). R11 carries the writer's `actorBoundAt`. New test `suspend_between_edge_and_enqueue_ends_the_work`. |
| S1 fan-out vs detached `flow.run` | Fixed: R23 makes the tick's `job_run` non-detached, runs reference it by `fan_out_job_run_id` only, overlap is defined. |
| S2 a run without an assignment binds the root | Fixed: R1's `CHECK`; R11 routes a null assignment to `runAs`; R18 keeps `PlatformWriter` tools in the step's node transaction. |
| S3 worker and handler model | Fixed: R7 binds every worker transaction and gives the handler a `JobDb` that opens only bound transactions. |
| S4 system collections stayed `root` | Fixed: R9, R30, R32 list each collection's new scope and the ones that stay `root`; migration-made tables take kn-db's `tree_policies` SQL function. |
| S5 a signal outside reach is `400` | Fixed: R19 and the case expect `400 reference` at `/data/relationships/run`. |
| S6 start state read at the root profile | Fixed: R11 projects the start state with the chosen assignment at the run's node; DB test added. |
| S7 later assignments change `runAs`'s profile | Fixed: R14 re-checks the grantor's cover at run time (`not-covered`). |
| S8 `RetryCovered` | Fixed in R5 with its test. |
| S9 `Flow.OrgContextEnded` must not be caught | Fixed in R4 with its test. |
| S10 steps on `root` collections | Fixed: R18 names `Record.Forbidden` `root-collection`; new case "a run below the root cannot read a root collection". |
| S11 the opened surfaces were not audited | Fixed: R57 lists them; R60 says later readers of output are audited by R57. |
| S12 other producers, kn-notify, nullability | Fixed: R36 names each producer's node; R37 adds kn-notify, makes the columns `NOT NULL`, and adds the header verdict. |
| S13 new claim members break released SDKs | Fixed: R43 plans the SDK release first and kn-billing's move; §7 updates the claim description. |
| S14 module `reach` skips the owner rule | Fixed: R44 limits out-of-tree modules to `self`/`root-only`/`public` (`treeReachNotEnforced`); R46 states the module's promise and the consent text; §4 row. |
| S15 kn-mcp below the root needs slice 05 | Fixed: A5, R54; the kn-mcp cases also need `p9/05`. |
| S16 security paths | Fixed: §8 adds `core-approvals/`, `flow_runs.rs`, `core-outbox/`, kn-nats' envelope and consumer, `module_fanout.rs`, `module_deliveries.rs`, the two module schemas. |
| S17 missing negatives | Fixed: the sibling's fan-out run is not seen from A1; an ancestor's approval request and assignment are not seen from A1; kn-mcp's list leaves out `at-a2` unless it moved. Bulk: the existing bulk case already shows A1 cannot touch A2's row, and "bulk jobs are listed in reach" checks A1 does not list A's job. |
| S18 flaky setting case | Fixed: PATCH a leftover value else POST; poll the effective setting until `off`. |
| S19 the setting's scopes | Fixed in R59. |
| N1 schema path | Fixed in §7. |
| N2 R65's labels | Fixed. |
| N3 R1 and R37 | Fixed: R1 says an outbox row is not work. |
| N4 R50 overlaps 03 R39 | Fixed: R50 cites 03 R39 and adds only the assignment. |
| N5 envelope key order | Fixed in R36 (after `tenantId`; golden examples updated). |
| N6 R14 tie-break, R21 with `fanOut`, R16 with `fanOut` | Fixed in R14, R21, R16. |
| N7 test map gaps | Fixed: R3's row names both cases; R63 has a black-box `409 IN_USE` check in the suspended-run case. |
| N8 webhooks on custom hosts | Fixed: R13 runs a webhook at the root whatever the host; A4 rewritten. |
| N9 node cap and `rowCount` | Fixed: `audit.ancestor-reads.max-nodes` is a platform setting; `rowCount` counts rows strictly below N. |
| N10 delete events, `orgNode` name clash | Fixed: R36 names a delete's node; R56 uses `actorOrgNode` / `actorOrgAssignment`, and the cases read those. |
| N11 a presigned link in logs | Fixed: the case prints only the status. |
| N12 R29's `NodeContext` | Fixed: R29 names `NodeBinding::node`. |
| N13 `ORG_CONTEXT_ENDED` in `errors.yaml` | Fixed in §7. |
| N14 the unique key | Fixed in R24. |
| N15 serial cases depend on each other | Fixed: the fan-out case keeps only the fixture's `at-` records. |
