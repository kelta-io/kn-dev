# Phase 3 — Automation

**Phase closure:** closed by maintainer decision on 2026-11-12. See [closeout.json](closeout.json) and [documented history](../../docs/history.md#phase-3). The [cumulative Phase 5 gate](../../reports/p5-gate.json) passed on 2026-12-30 and supplies the first paired proof of this phase. The planning status and individual slice table below are historical.


Scope and gate: `ROADMAP.md` → Phases → Phase 3. Every slice below gets its spec from
[`../_template.md`](../_template.md) just before it is built (extractor ≠ implementer). Inventory
rows are the 19 `target.phase: 3` rows of `inventory/features.yaml`; each maps to exactly one
slice (its `planned: slice p3/<n>` note says which).

**Status (2026-11-12):** ✅ Closed by Craig's decision: "just pass phase 3 gate as complete. we will catch anything in phase 4". Every slice is built.
No gate run passed twice on both topologies, and the Phase 4 gate re-runs every Phase 3 case
([16](16-gate.md) §9). Earlier status (2026-11-08): ⚪ Draft. Slice list, order and design calls written while Phase 2's
final gate runs (candidate p2-b12). Specs [01](01-jobs-schedules.md),
[02](02-flow-definitions.md), [03](03-flow-runs.md), [04](04-retention.md) and [05](05-credentials-vault.md) are reviewed: Craig approved all
five on 2026-11-08 ("i approve them all"), so their kn-protocol PRs and implementer sessions may
start, wave by wave (→ Order and waves). Spec [06](06-record-tools.md) is drafted; Craig
decided its Q1 (→ Decisions). Spec [11](11-approvals.md) is drafted; Craig decided its Q1 (→ Decisions). Spec [15](15-git-connector.md) is drafted and revised after the reviewer bot. On 2026-11-09 Craig approved every Phase 3 spec as written ("auto approve everything", → Decisions): 06, 08, 11 and 15 are reviewed, and [07](07-record-triggers.md), [09](09-event-triggers.md), [10](10-email-step.md), [12](12-approvals-ui.md), [13](13-flow-designer.md), [14](14-webhooks.md) and [16](16-gate.md) are written and reviewed under that approval. Every Phase 3 spec is written. Slices 01 to 15 are built; 16 closed by decision on 2026-11-12. Craig decided
Q1–Q6 as recommended on 2026-11-08 (→ Decisions).

**Scope.** Today's automation jobs, each with the simplest design that does the job: a tenant
automates record work with flows (launched, record-triggered, scheduled, event-triggered), pauses
a flow until a time or a signal, routes a record through approvals with a locked record and an
inbox, sends mail from a flow, runs and watches scheduled work, keeps secrets for integrations in
a vault, and saves its configuration to git from the UI. **Data-driven** (ROADMAP → Data-driven
platform): the `flow-tools` catalog drives the engine's tool dispatch and the designer's forms;
`trigger-types` lists what can start a flow; `event-types` (slice p2/11's catalog, which already
names each event's payload schema) serves those schemas to the designer and to event triggers; `job-types` makes every sweep and retention
loop a visible, pausable `scheduled-jobs` row; `credential-types` types the vault. **Tenant config
as code** (Guiding rule 10; spec p2 → Decisions, Q4): the per-tenant git connector, GitHub first.

**Gate:** every Phase 1 and Phase 2 suite again, plus the Phase 3 Kelta Next suite
`acceptance/automation/` (flows end to end, Wait/resume, scheduled jobs, approvals and the inbox,
email send, the vault, the git connector, inbound webhooks) and each slice's cases in
the existing suites, green twice in a row on **both** topologies from fresh volumes, on one pinned
`distribution.yaml` (→ The gate). After this gate a tenant that uses only core features can start
its migration (ROADMAP → Phase 7).

## Slices

| # | Slice | Repo | Inventory rows | Depends on | Spec |
|---|---|---|---|---|---|
| 01 | Jobs and schedules: the durable job queue (kn-sdk-rust `kn-jobs`: one claim path for every background job, leases, retries with backoff, dead jobs), the `job-types` catalog, `scheduled-jobs` as a config type (cron with an IANA time zone, parameters checked by the type's schema, active, overlap and missed-run policies), `job-runs` as the run log, run now / pause / resume, the cron check | kn-sdk-rust, kn-core, kn-protocol, kn-dev | `core.flows.scheduled-jobs` | — | [✅ Built](01-jobs-schedules.md) |
| 02 | Flow definitions and the automation catalogs: `flows` as a config type with a typed definition document (states, transitions, Retry/Catch, timeouts) checked on save, every save a version (no draft or publish, spec C4), the `flow-tools` catalog (core tools; module and subflow tools), the `trigger-types` catalog | kn-core, kn-protocol, kn-dev | `core.flows.definitions`, `core.flows.step-catalog` | — | [✅ Built](02-flow-definitions.md) |
| 03 | Flow runs: the interpreter on 01's queue (one step per job, state saved between steps), JSONPath (RFC 9535) with one input shape, Retry/Catch, enforced step and run timeouts, limits as settings, runs and step logs as resources (launch, read, cancel, retry), the step-log level, run-as, subflows, the `flow.run` job type (a flow's schedule) | kn-core, kn-protocol, kn-dev | `core.flows.engine`, `core.flows.executions`, `core.flows.schedule-triggers` | 01, 02 | [✅ Built](03-flow-runs.md) |
| 04 | Retention job types: `job-runs`, `flow-runs`, `record-versions` (spec p2/30, design call 5 of Phase 2), `audit` (spec p2/11), PAT and quota-period cleanup (specs p2/01, p2/06), kn-notify's email log (spec p2/07); each reads its existing setting, dry-run first | kn-core, kn-notify, kn-protocol, kn-dev | `core.flows.log-retention` | 01, 03 | [✅ Built](04-retention.md) |
| 05 | Credentials vault (security): `credentials` as a config type (name, type and non-secret properties in the tree; the secret write-only, sealed with spec p2/21's key ring and bound to its destination), platform credentials, the `credential-types` catalog with `github-token` (Q5) and `smtp-login`, the test action, `kn-egress` (the outbound guard), a reviewed read capability per consumer (kn-notify's SMTP auth first, then 14 and 15), the vault pages as seeded views; static types only, OAuth 2.0 types join with their first consumer (Q6) | kn-core, kn-sdk-rust, kn-edge, kn-notify, kn-protocol, kn-dev | `core.tenancy.credentials-vault` | — | [✅ Built](05-credentials-vault.md) |
| 06 | Record tools (security): `record.create`, `record.update` (today's `UPDATE_RECORD` and `FIELD_UPDATE`), `record.delete`, `record.query` and `record.aggregate` (spec p2/03's filters and aggregates), each through the write and read pipelines as the run's principal: authorization, validation rules, system-maintained fields (spec p2/24), events | kn-core, kn-protocol, kn-dev | `core.flows.record-actions`, `core.flows.sql-query` (Q3: `change`) | 03 | [✅ Built](06-record-tools.md) |
| 07 | Record triggers: the `record` trigger type (collection and change types required, the changed fields an update must touch, a BOOLEAN condition from spec p2/16, all checked on save); a work consumer on `KELTA_RECORDS` starts one run per matching active flow and event, exactly once; the run acts as the writer (the flow's run-as user for an approval's change or an unattributed one), with the record at `$.record` as the actor reads it; spec p3/09's chain-depth guard; runs filtered by record; a launch against a record | kn-core, kn-protocol, kn-dev | `core.flows.record-triggers` | 06 | [✅ Built](07-record-triggers.md) |
| 08 | Wait and resume: Wait for a duration, until a time or until a signal (declared by the flow, sent through the API, keyed to a map item; events as a signal source `later`, spec p3/09 D5), inside Parallel and Map too; a waiting run holds no worker and resumes on 01's queue; cancel and the run timeout while waiting | kn-core, kn-protocol, kn-dev | `core.flows.wait-resume` | 03 | [✅ Built](08-wait-resume.md) |
| 09 | Event triggers: a flow starts on a triggerable `event-types` entry (Phase 3: eight tenant audit entries; module events from Phase 4; tenant topics with publish-event, `later`), read from `KELTA_EVENTS`, which the audit writer fills through the outbox; the entry's `inputSchema` types `$.input` and is served to the designer; one run per flow and event, as the run-as user; the chain-depth guard that record triggers share | kn-core, kn-protocol, kn-dev | `core.flows.nats-triggers` | 03 | [✅ Built](09-event-triggers.md) |
| 10 | The email step: kn-notify's `notify.email` tool (template, recipients from the run, the record), sent through `notify.send` and logged as a workflow mail on the record's timeline; the module tool port that runs every `port` tool | kn-notify, kn-core, kn-sdk-web, kn-dev | `notify.email-alert-action` | 06 | [✅ Built](10-email-step.md) |
| 11 | Approvals (security): `approval-processes` as a config type (an entry condition that is evaluated, which today's is not; ordered steps; approvers by user or by a user field of the record; what submit, approve, reject and recall change on the record, through the write pipeline instead of today's raw SQL), submit / approve / reject / recall as actions on approval resources, the record lock as a write-pipeline check on update and delete (today's hook never fires), the `approval.submit` tool, reads limited to the submitter, the approvers and the record's readers (today every tenant user reads every approval) | kn-core, kn-protocol, kn-dev | `core.approvals.processes`, `core.approvals.runtime` | 06 | [✅ Built](11-approvals.md) |
| 12 | Approvals in the app (security, for two read paths): the inbox as a seeded app view over the caller's pending assignments and submissions, submit / approve / reject / recall / cancel as record actions driven by the record's `meta.approval` (which honours the lock), approvals and flow runs as `activity-sources` rows on the record timeline (Phase 2 design call 6; runs projected for the record's readers), a menu link `count` for what waits on the caller, and "run a flow" as the view runtime's `flow.launch` action, a launch naming its record | kn-core, kn-shell, kn-sdk-web, kn-protocol, kn-dev | `core.approvals.inbox` | 11 | [✅ Built](12-approvals-ui.md) |
| 13 | Flow designer: flows, runs and the canvas as seeded views and blocks of the setup bundle (spec p2/41); each step's form rendered from its `flow-tools` config schema, triggers from `trigger-types`, the payload fields from `event-types`; the run monitor | kn-shell, kn-sdk-web, kn-core, kn-dev | `core.flows.designer` | 02, 03 | [✅ Built](13-flow-designer.md) |
| 14 | Inbound webhooks (security; Q1): the `webhook` trigger type, `POST /{slug}/hooks/{flow}` (a public core route, Standard Webhooks: `webhook-id`, `webhook-timestamp`, `webhook-signature`), the secret a `webhook-secret` credential bound to its flow and read through the `flows.webhook` capability, one identical `401` for every failure, the tolerance window, one run per delivery id, a body limit, `202` before the run; a signal from a webhook is `later` | kn-core, kn-protocol, kn-dev | `core.flows.webhook-triggers` (Q1: `port`) | 03, 05 | [✅ Built](14-webhooks.md) |
| 15 | Git connector (security): branch and path as local tenant settings (never in the tree) and the repository from the credential's binding, the GitHub credential in the vault (05's `github-token` type and `kn-egress`; the GitHub App type later: Q5), the `config.git` read capability (its destination check is the credential's own `apiBaseUrl` and `repository`, spec p3/05 C13), "save to git" (export, commit what differs from the base branch on the environment's save branch, open or keep its pull request), drift as the `core.config-git.drift` job type, seeded and shown in the UI; plain git over HTTPS later | kn-core, kn-shell, kn-dev | — (enhancement; spec p2 → Decisions, Q4) | 01, 05 | [✅ Built](15-git-connector.md) |
| 16 | Gate run: `acceptance/gate/p3.yaml`, the Phase 3 suites on both topologies, twice; parity report v3; the automation suite and the GitHub stand-in in the gate stacks, a released phase-3 `distribution.yaml`, budgets from the list | kn-dev | — | all | [✅ Closed by decision](16-gate.md) |

Security slices (05, 06, 11, 14, 15) get the reviewer bot on the spec, and their code PRs touch
security paths (kn-core authz and the vault, kn-edge; 06: a run's authorization evidence): CLAUDE.md rule 10 applies as it stands when
they are built (Phase 2's exception ends at its gate).

## Order and waves

The order follows the dependencies. Jobs (01) and definitions (02) start at once; the engine (03)
needs both; everything a flow does (06–10) needs the engine; approvals (11) need record tools; the
vault (05) is independent of flows and is needed by webhooks (14) and the git connector (15).

| Wave | Slices | Can start when |
|---|---|---|
| 1 | 01, 02, 05 | now: each needs only Phase 2 |
| 2 | 03 (01, 02), 04 (01; its `flow-runs` entry lands with 03) | as soon as its slices in brackets are built |
| 3 | 06 (03), 08 (03), 09 (03), 13 (02, 03), 15 (01, 05) | as above |
| 4 | 07 (06), 10 (06), 11 (06), 14 (03, 05) | as above |
| 5 | 12 (11) | as above |
| 6 | 16 | every other slice built |

The longest path is 01/02 → 03 → 06 → 11 → 12: start it first. A slice may start before its wave
when its spec can be written against the contracts of the slices it needs; it lands after them.

## Definition of done (every slice)

Phase 2's (spec p2 → Definition of done) applies: the round trip for each new config type
(`flows`, `scheduled-jobs`, `approval-processes`, `credentials`), JSON:API through `kn-jsonapi`
for every route, every read path under every authorization rule, and staging checks. Phase 3 adds:

- **Catalog entries join with their engines** (Phase 2 design call 3). A `flow-tools`,
  `trigger-types`, `job-types` or `credential-types` entry lands with the code that runs it; no
  entry exists that cannot work.
- **Every remote call and every step has an enforced timeout** (CLAUDE.md rule 8), and each limit
  is a setting with a seeded default (rule 1).
- **Black-box cases** go in `acceptance/automation/` with `forSlice('p3/NN')`, and the suite
  README's inventory table names the rows. Phase 3 cases never go into a suite that the Phase 1
  or Phase 2 gate lists with a fixed `cases:` count (`acceptance/gate/p2.yaml`): a later-phase
  case still counts as listed there. A Phase 3 slice that must test inside such a suite waits for
  slice 16 to move the count.

## Design calls made by this plan

The slice specs inherit these; an extractor who finds one wrong changes it in its spec with the
reason.

1. **One job queue for all background work** (ROADMAP → core-outbox). kn-sdk-rust `kn-jobs`:
   a `job_queue` table in each service's schema, claimed with `FOR UPDATE SKIP LOCKED` and a
   lease. The claim is platform queue infrastructure like the outbox relay: one labelled
   `PlatformTx` that returns only `(tenant, job id)`, and each job then runs in its own
   `TenantTx` (CLAUDE.md rule 4 gains "the job queue's claim" beside "the outbox relay"). Flow
   steps, resumes, scheduled runs and retention sweeps all use it; search's own retry tables
   (spec p2/32) may move onto it later.
2. **A schedule is a `scheduled-jobs` row, never a field of something else.** A flow's schedule
   is a row of the `flow.run` job type naming the flow, so one scheduler, one log and one
   pause/resume serve flows, sweeps and module jobs. The designer edits that row. Today's
   `SCRIPT`, `REPORT_EXPORT` and `DATA_EXPORT` job kinds join `job-types` with their engines
   (scripts: after Phase 4, Q2; reports: `kn-analytics`, not planned (2026-11-17); data export: `kn-dataops`, Phase 6).
3. **The flow language stays a States-Language-style JSON document**, Kelta Next's own, specified
   by a JSON Schema in kn-protocol: a converter (Phase 7) maps today's flows onto it, so tenants
   keep their flows. One run-state shape for every trigger (ROADMAP pitfall): a launch's input is
   `$.input` exactly once, a record trigger's record is `$.record`, the trigger is `$.trigger` and
   the run is `$.run`; nothing is wrapped twice. JSONPath is RFC 9535. `${…}` string templates are
   replaced by `.$`-suffixed keys, so a path is never parsed out of a string.
4. **A tool is a catalog entry, not a handler wired in code.** `flow-tools` rows name the tool's
   input and output schemas, its config schema (which the designer renders), its default retry and
   timeout and its implementation: `core` (a handler in kn-core), `port` (an internal port of a
   system module, like `notify.send`), `flow` (a tenant subflow tool) and, later, `module` (protocol
   v2, Phase 4), `api-operation` (`kn-external-data`) and `script` (after Phase 4: Q2).
5. **A run is durable between steps, not inside one.** Each step is one job: it reads the run's
   state, runs one state, saves the new state and enqueues the next step in one transaction (or
   finishes the run). A crash repeats at most the step in flight; tools whose effect is outside
   the database carry an idempotency key (the step's id) to their port.
6. **A run acts as a principal.** A launched run acts as its caller; a record-triggered run as the
   user who wrote the record (kelta#2137); a scheduled or event-triggered run as the flow's
   configured run-as user, which must exist and be active. Every record tool goes through the
   ordinary read and write pipelines as that principal, so authorization, field security and
   validation apply. Flows write system-maintained fields as that principal, with the `WORKFLOW`
   change source (spec p3/06 C5): spec p2/24 reserved no flow writer, a platform writer skips
   authorization, and writers are compile-time constants, so none can be named per flow.
7. **Approvals are records of system collections with actions**, JSON:API resources like any
   other, not RPC endpoints: submit creates an `approval-requests` row, recall and cancel change
   it, and approve and reject change the approver's own `approval-assignments` row (spec p3/11
   C6). The lock is a write-pipeline check, so every write path honours it.
8. **Admin and inbox screens are views** (spec p2/41): the flow list, the flow editor, the run
   monitor, the scheduled-jobs page, the vault page, the approval process editor and the inbox are
   seeded `ui-views` rows of catalog blocks, editable in the view builder. No hard-coded page.
9. **NATS subjects are not a tenant contract** (Guiding rule 1). Today's
   `kelta.trigger.<tenantId>.<topic>` was a black-box subject; Kelta Next's event triggers read
   catalog events on `KELTA_EVENTS`, and an outside system starts a flow through the launch API (a
   PAT) or an inbound webhook (14). `streams.spec.ts › the other kept streams…` splits by owner in
   slice 09 (`KELTA_EVENTS`) and drops `KELTA_TRIGGERS`.
10. **Retention is job types reading settings.** Every log that Phase 1 and 2 left growing (record
    versions, audit, job runs, flow runs, PATs, quota periods, the email log) gets a job type whose
    parameters are its existing `*.retention*` settings, with `dry-run` on by default as today.
    Per-collection record retention, legal hold and erasure come when a tenant needs them (Q4).
11. **The git connector is GitHub's REST API over the vault**, no git binary in the image: it
    exports the tree (spec p2/20), compares each file's blob id with the base branch head's tree
    listing (git data API: one listing, no file downloaded), commits the changed files in one
    commit on the environment's save branch, moved only by fast-forward, and opens or keeps its pull
    request. Drift is the seeded system
    job `config-git-drift`, which makes the same comparison daily and stores its counts. The
    connection (credential, branch, path, environment) is `local` settings, never in the tree
    (spec p3/15; built, first in kn-core v0.44.0, with the build's calls in its §10).

## Cut or merged

| Item (ROADMAP or inventory) | Done by | Why the job is still done |
|---|---|---|
| Flow schedule as a trigger config (`core.flows.schedule-triggers`, `GET /api/flows/{id}/schedule`, `/runs`) | 01, 03 | a `flow.run` scheduled job (design call 2); its runs are `job-runs` and `flow-runs` rows filtered by the flow |
| `FIELD_UPDATE` | 06 | `record.update` with the record from the trigger |
| Flow step resource list (`GET /api/flows/resources`) | 02 | the `flow-tools` catalog, read through the generic collection API |
| `validate-cron` endpoint | 01 | the `scheduled-jobs` validator answers on save, and a dry `plan` of the row checks it without saving |
| Flow and job log retention as two sweeps | 04 | job types over one queue |
| `kelta.trigger` subject for outside publishers | 03, 14 | the launch API with a PAT, or an inbound webhook (design call 9) |
| Approval history, status and lock-status endpoints | 11 | reads of `approval-requests` and their steps, filtered by record |

## Not in Phase 3

Rows the inventory decided `later` by prod usage that the ROADMAP's Phase 3 paragraph still names.
Each is one slice when a tenant needs it; the seam that keeps it cheap is named.

| ROADMAP item | Row | Usage | Seam kept |
|---|---|---|---|
| events as a source of wait signals | `core.flows.wait-resume` (part) | 0 flows wait on an event; nothing ever resumed one | an event source writes `flow-signals` rows like the API (spec p3/08 C9), with a lookback for the check-then-wait race (spec p3/09 D5) |
| scripts, record scripts, invoke-script (Q2) | `core.scripts.scripts`, `core.scripts.script-triggers`, `core.scripts.record-scripts`, `core.scripts.invoke-script-action` | 0 scripts; `INVOKE_SCRIPT` 39 active steps in 2 tenants | the `script` tool implementation (design call 4); Phase 4's wasm runtime is the sandbox. Built as [p8/42](../p8/42-flow-script-step.md), the core tool `script.run` |
| HTTP callout, outbound message | `core.flows.http-callout` | 1 active step in 1 tenant | a `core` tool with a vault credential (05) |
| decision, log message, trigger flow | `core.flows.logic-actions` | none; Choice does the branching | subflow tools (03) do trigger-flow's job |
| publish event | `core.flows.publish-event` | none | tenant `event-types` entries (09) |
| screen / member-launchable flows | `core.flows.member-launchable` | no signal | the launch API's run-as (03) |
| user anonymization, erasure | `core.identity-data.anonymization` | 0 requests | retention job types (04), Q4 |
| outbound webhooks | `webhooks.outbound` | 8 requests | `kn-webhooks`, Phase 5 |
| call API | `external-data.call-api` | 12 active steps in 2 tenants | the `api-operation` tool implementation, `kn-external-data` |

## Carried from Phase 2

| Deferred in Phase 2 | Slice |
|---|---|
| Record-version retention sweep (Phase 2 design call 5; spec p2/30) | 04 |
| `audit-retention` job type and the storage watermark (spec p2/11 C10, Q6) | 04 |
| Expired and revoked PAT cleanup (spec p2/01) | 04 |
| Quota period sweep (spec p2/06) | 04 |
| Email log retention (spec p2/07) | 04 |
| SMTP authentication through a vault credential (spec p2/07 design call 1) | 05 |
| Secret references `x-kn-ref` to `credentials` (spec p2/08) | 05 |
| Approvals and flow runs on the activity timeline (Phase 2 design call 6; spec p2/30) | 12 |
| "Run a flow" record action (spec p2 → Cut or merged, quick actions) | 12 |
| Flows writing system-maintained fields (spec p2/24) | 06 |
| The git connector (spec p2 → Decisions, Q4) | 15 |
| `streams.spec.ts › the other kept streams…` (`KELTA_EVENTS`; `KELTA_TRIGGERS` dropped, spec p3/09 C4) | 09 |

## The gate

Slice 16 reuses slice p2/39's phase-generalized runner; nothing else about the gate changes.

- **The gate list** `acceptance/gate/p3.yaml`, with `env: { KN_PHASE: "3" }`: every Phase 2 entry
  again, the new `acceptance/automation/` suite, and each slice's cases in other suites (which move
  their `cases:` counts then).
- **Later-phase cases by rule** (Craig, 2026-11-02): a case tagged `forSlice('p4/…')` or later is
  out of the Phase 3 gate.
- **The stacks**: no new service. Mailpit (Phase 2) receives the email step's mail; the git
  connector's cases run against a disposable GitHub-API stand-in in the stack (slice 15 picks it),
  never against github.com.
- **Exit**: both topologies pass twice in a row on one `distribution.yaml` hash and one kn-dev
  commit; `reports/p3-gate.json` and `reports/p3-parity.md` committed; tag `phase-3`; ROADMAP's
  Phase 3 status.

## Questions for Craig

Product calls only; each with a recommendation. Craig accepted every recommendation on 2026-11-08
(→ Decisions).

- **Q1. Inbound webhook flows in Phase 3?** `core.flows.webhook-triggers` is `later` (14 requests
  in 30 days), but the ROADMAP's Phase 3 gate names inbound webhooks, and the tenants sending them
  cannot move without them. *Recommendation:* re-decide it `port` in Phase 3 as slice 14, with
  Standard Webhooks signatures and the secret in the vault.
- **Q2. Scripts stay out of Phase 3?** No tenant has a script, script trigger or record script, but
  2 tenants have 39 active `INVOKE_SCRIPT` steps. The sandbox is Phase 4's wasm runtime (WIT world
  `kn:extension`), which modules need anyway. *Recommendation:* keep the script rows `later`, drop
  "scripts" and "record scripts" from the ROADMAP's Phase 3 list, and build the `script` tool right
  after Phase 4, before those two tenants move.
- **Q3. `SQL_QUERY` becomes `record.query`?** The row is a reviewed `port`, but raw SQL from a flow
  runs outside authorization, field security and the query engine's limits, and Phase 2's
  aggregates (spec p2/03) answer the counts and sums flows use it for. *Recommendation:* re-decide
  `core.flows.sql-query` as `change`, done by `record.query`; the Phase 7 converter maps each
  tenant's queries and flags any that need more.
- **Q4. Retention and erasure policies in Phase 3: logs only?** The ROADMAP calls them foundational,
  but per-collection record retention, legal hold and GDPR erasure have no use today
  (`core.identity-data.anonymization` 0 requests, `telehealth.archival` 0 rows). *Recommendation:*
  Phase 3 ships retention of the platform's own logs (slice 04); record retention, legal hold and
  erasure become one slice when a tenant needs them, on the same job types and data
  classification (spec p2/21).
- **Q5. Git connector credential: a fine-grained personal access token first?** A GitHub App needs
  registering an app per install and a private key in the vault; a fine-grained PAT scoped to one
  repository works for any install today. *Recommendation:* the PAT credential type first, the
  GitHub App type second (it joins `credential-types` without a change to the connector).
- **Q6. OAuth 2.0 credentials in the vault?** Today's vault can run an authorization-code flow
  (7 tenants hold 14 credentials, 0 requests in 30 days), but it never refreshes a token and never
  mints one for a client-credentials credential, so neither OAuth type works end to end. Phase 3's
  consumers (SMTP auth, GitHub, webhook secrets) need only static secrets. *Recommendation:* static types in Phase
  3; OAuth credentials join with their first consumer (`kn-external-data`'s call API or an OAuth
  SMTP provider), as a `credential-types` entry plus a refresh job type.

## Decisions

Craig's product calls on this plan (2026-11-08): Q3 first ("lets go with your recommendation it
sounds safer"), then the rest ("i agree with all your recommendations"). The slices above follow
them.

- **Q1. Inbound webhooks are in Phase 3.** `core.flows.webhook-triggers` is re-decided `port`, slice
  14: Standard Webhooks signatures, the secret in the vault (05), and the cases in the gate's
  `acceptance/automation/` suite. The tenants that send webhooks today can then move after this
  phase's gate.
- **Q2. Scripts stay `later`.** The four `core.scripts.*` rows keep their decision, and the ROADMAP's
  Phase 3 list drops scripts and record scripts. The `script` tool (design call 4) is built right
  after Phase 4, on its wasm runtime, before the two tenants with `INVOKE_SCRIPT` steps move.
- **Q3. No raw SQL in flows.** `core.flows.sql-query` is re-decided `change`, done by slice 06's `record.query`. RLS
  would keep a SQL step inside its tenant, but not inside the rules a tenant sets: profile
  permissions and owner scope (Cedar row predicates), field security, server-only and encrypted
  fields, and the query engine's limits are applied by the engine, not by Postgres. A raw query
  also makes the physical schema (table and column names, companion columns) a contract that
  tenant flows depend on. A read-only SQL tool (a `SELECT`-only role on the tenant's data schema,
  views without server-only and encrypted columns, `VIEW_ALL_DATA` actors only) was weighed and not
  chosen: it needs a new role switch beside kn-db's DDL session (CLAUDE.md rule 4) and still exposes
  the physical schema. The Phase 7 converter maps each tenant's `SQL_QUERY` steps to `record.query`
  and lists any it cannot map for a decision before that tenant moves.
- **Q4. Retention in Phase 3 is the platform's own logs** (slice 04). Per-collection record
  retention, legal hold and erasure (`core.identity-data.anonymization`, `telehealth.archival`, both
  `later`) become one slice when a tenant needs them, on 04's job types and spec p2/21's data
  classification.
- **Q5. The git connector's first credential is a fine-grained personal access token** scoped to
  one repository (slice 15). The GitHub App type joins `credential-types` later without a change to
  the connector.
- **Q6. The vault ships static credential types in Phase 3** (slice 05). OAuth 2.0 types join with
  their first consumer (`kn-external-data`'s call API or an OAuth SMTP provider), as a
  `credential-types` entry plus a refresh job type.
- **Spec p3/06 Q1. `MANAGE_WORKFLOWS` is admin-grade** (Craig, 2026-11-08: "Accept Q1"). A run acts
  with its actor's permissions, so authoring flows is acting as other users: the permission says so,
  the seeded Solution Manager profile loses it, and naming or editing another user's `runAs`, or
  retrying their run, needs a superset of that user's grants (spec p3/06 C17).
- **Phase 3 runs without review stops** (Craig, 2026-11-09: "keep going until phase 3 is complete.
  auto approve everything"). Every Phase 3 spec, drafted or still to write, is approved as written
  (`🟡 Spec reviewed`), and Phase 3 PRs, security PRs included, merge on green checks until the
  Phase 3 gate passes (CLAUDE.md rule 10, Phase 3 exception). Product questions still go to Craig;
  the reviewer bot still reviews security slice specs.
- **Spec p3/11 Q1. `MANAGE_APPROVALS` is admin-grade** (Craig, 2026-11-08: "Accept Q1"). A process
  writes fields past grants and its approvers read records owner scope would hide, so the
  permission becomes setup-grade, says so, and leaves the seeded Contract Manager profile (spec
  p3/11 C17).
