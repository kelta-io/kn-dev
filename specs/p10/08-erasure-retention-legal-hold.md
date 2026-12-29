# P10.08 — Erasure, retention and legal hold: anonymize or delete personal data, on schedule or on request

> **Amended by [p6/17](../p6/17-form-documents.md) R33 (2026-12-28):** R11, R31, R39, R45: a kept document holds a delete erasure and a purge, and is reported with its `keepUntil`.
> **Status:** 🟢 Built (2026-12-16, second pass), except the shell's pages beyond a read-and-edit
> list, which are seeded data (`core.erasure` and its form and detail views) and are not yet
> exercised by a Browser test. Built: the data model and migration `0360`, the permissions and
> settings, the `ERASURE` history source and `ERASED` change type, the hold check (R30-R32), the erase
> operation (`Pipeline::erase`, R11-R14, R16, R43, R44) with rollups recomputed, the request, hold,
> policy and rule hooks, the three jobs, the audit events, the field checks of R1-R3, the seal
> override of a delete erasure (R43), history and audit retention that keep held records (R33), the
> purge's `legalHold` blocker (R45), `kn erasure reapply` (R40), the `users` path with audit
> redaction (R18, R46), kn-files' `attachments` consumer (R15) and the generated report (R39). This
> slice amends p2/47 R1 and R7 (R43) and p9/12 R40 and R54 (R45, R15). Draft of 2026-12-15. Security slice: it permanently destroys tenant data, changes
> who may delete and what a delete means, and touches the record pipeline, history, search, files
> and the audit trail. Craig reviews the spec; the reviewer bot reviews it too.
> **Repos:** kn-core (`core-metadata`, `core-model`, `core-jobs`, `core-search`, `core-authz`,
> `core-org-tree`), kn-files, kn-protocol, kn-sdk-rust (`kn-audit`), kn-shell (setup pages), kn-dev
> (acceptance, inventory) · **Extractor session:** the session that adds this file ·
> **Implementer session:** a different session (CLAUDE.md → Spec workflow).
> **Reference:** none for the feature. Today's Kelta hard-deletes, keeps history snapshots, marks
> personal fields with a classification only, and anonymizes only a user (p1/06 R18). This spec
> reads Kelta Next as of `origin/main` `2112f4cbd`: kn-core `core-jobs/src/retention/*`,
> `metadata/system/records/job-types.json`, `metadata/system/platform/setting-definitions.json`
> (`history.retention.*`, `audit.retention-*`), `core-metadata` history and pipeline, kn-protocol
> `schemas/config/types/fields.v1.schema.json` (`classification`) and
> `schemas/metadata/record-version.v1.schema.json`, `kn-core/docs/events.md`, and specs p2/11, p2/21,
> p2/30, p2/32, p2/47, p3/04, p6/04, p9/12.

"Spec pN/NN" names another slice and its terms are used as defined there. In this spec:

- **classified field**: a field whose `classification` is `pii`, `sensitive` or `secret` (p2/21 R15).
- **anonymize**: overwrite a record's personal values and keep the record: its id, its references,
  its non-personal fields and its place in every list stay.
- **erase**: anonymize or delete. **Hard delete** is today's delete.
- **subject**: the record a person's data hangs from (a customer, an employee, a contact).
- **erasure set**: the subject and the records its erasure reaches (R20).
- **retention policy**: data that says when records of a collection expire and what happens (R5).
- **legal hold**: data that says "do not erase or delete these records" (R28).
- **tombstone**: the row kept when a record is erased: its id, never a value (R16).

## 1. Scope

Inventory rows: new `core.erasure.anonymize`, `core.erasure.subject-request`,
`core.retention.policies`, `core.legal-hold`.

**The jobs.** A tenant that keeps personal data must be able to (1) delete or anonymize records
when their retention period ends, with the period set per collection as data; (2) erase one
person's data on request, across every record that carries it; (3) **suspend** all of that for
records that are the subject of a dispute, an audit or an investigation (a legal hold); (4) show
a regulator, per request, what was erased where and what was kept and why; and (5) keep records the
law says it must keep (an issued invoice, a ledger entry) while still removing the personal data
inside them. Kelta Next today does none of it generically. `classification: pii` is "reported
only" (p2/21 C8). A delete removes the row but leaves every version of it in history (p2/30 R8,
R2: versions outlive the record), its search documents until the indexer sees the event (p2/32 R9),
its attachments until kn-files' consumer runs (p6/04 C11), and its values in events for the stream's
24 hours. History retention keeps a record's newest version for ever (p3/04 C11). Only an org-node
purge (p9/12) removes a whole subtree, with its history and search rows. A user can be
`ANONYMIZED` (p1/06 R18), but no other record can.

**What this slice makes work.**

1. **Field erasure behavior as data**: a `classification` already says what a value is; two new
   field attributes say what erasure does to it (R1–R4).
2. **`retention-policies`** (a config type): per collection, which records expire, when (a date
   field plus days), and whether they are anonymized or deleted (R5–R10).
3. **The erasure operation** that anonymizes or deletes one record through the write pipeline and
   removes it from history, search, files and the event stream's image (R11–R19).
4. **Subject erasure requests**: `erasure-requests`, a plan with counts, a confirmation, a run,
   a report, over the references the subject owns (R20–R27).
5. **Legal holds**: `legal-holds`, which block every erasure, retention run, delete and (optionally)
   update of the records they match (R28–R35).
6. **Reads, writes and audit after erasure**: what a client sees, tombstones, audit events (R36–R42).
7. **Interplay** with seal rules (p2/47), the ledger (p10/04), org-node purge (p9/12), envelope
   keys (p10/18) and the audit store (p10/19) (R43–R47).

**Out of scope.** Soft delete (§5 Q1: not built; a tenant models "archived" with a lifecycle
state, p10/01). Restoring an erased record: erasure is irreversible. Erasing data held by a module
in its own store (the module learns from the event, R19, and erases its own copy). Erasing
backups (R40 is the procedure). Consent management and the data-subject intake form (a tenant
builds them with flows and views; this slice supplies the erasure those call).

**Gate suites moved:** none. Black-box cases in `acceptance/api/tests/erasure.spec.ts`,
`retention-policies.spec.ts` and `legal-holds.spec.ts`; org-tree cases in
`acceptance/org-tree/tests/offboarding.spec.ts` (one new case, R45).

## 2. Behavior

### Field behavior and what "personal" means

| # | Rule |
|---|---|
| R1 | The `fields` config type gains two attributes (kn-protocol `fields.v1`, `x-kn-field-type`): `erasureAction` (`clear`, `replace`, `keep`; default null) and `erasureReplacement` (a string, at most 200 characters, only with `replace`). A null `erasureAction` means: `clear` for a field whose `classification` is `pii`, `sensitive` or `secret`, `keep` for any other field. So classification alone is enough for the common case, and a tenant overrides per field. |
| R2 | `clear` sets the field (and its companion columns, p2/21 R14) to null. `replace` sets it to the replacement, where `{id}` is the record id, so a unique field stays unique (`erased-{id}`); `replace` is allowed on `string`, `text` and `email`-style string-storage fields only (`400 VALIDATION_FAILED` at `erasureReplacement` otherwise, and the replacement must pass the field's own format and length checks with a sample id). `keep` is refused on a `secret` field (`400`): a secret is always cleared. |
| R3 | A field that is `required` and has no non-null replacement cannot be cleared: saving it with an effective `clear` (explicit, or by classification) on a `required` field, or `erasureAction: clear` on one, is `400 ERASURE_REQUIRED_FIELD` at the field, with `meta.field`. The tenant picks `replace`, or drops `required`. A **system field** (`id`, the audit stamps, `orgNode`, `erasedAt`) is never touched by erasure. |
| R4 | `erasureAction` and `erasureReplacement` may change after creation (unlike `encrypted`, p2/21 R9): they are read when an erasure runs, not when a value is written. Changing either on a collection that has an `ACTIVE` retention policy is a security-grade config change (R10). |

### Retention policies

| # | Rule |
|---|---|
| R5 | `retention-policies` is a config type with natural key `collectionId:name`, a master-detail child of `collections` (as `validation-rules`, p2/26 and `seal-rules`, p2/47), `moduleWrite: user`, writable with `CUSTOMIZE_APPLICATION`. Attributes: `collectionId`, `name`, `description`, `active` (default `false`: a new policy is inert until activated), `basisField` (a field name of the collection with type `date` or `datetime`, or the system fields `createdAt` or `updatedAt`; required), `retainDays` (1–36 500; the record expires when `basisField` plus `retainDays` is in the past), `condition` (an optional boolean formula over the collection's own fields, compiled on save as a validation-rule condition, p2/26; null result is "does not apply"), `action` (`anonymize` or `delete`), `attachments` (`delete` or `keep`, default `delete`; R15). |
| R6 | A collection may hold at most `retention.max-policies-per-collection` policies (a setting, seeded 10, p2/40). A system collection takes none (`400 systemCollection`). A formula may not read a protected field (`PROTECTED_FIELD`, as rules do). A field a policy's `basisField` or `condition` names cannot be deleted (`409 IN_USE`, `x-kn-ref` `onDelete: restrict`). Saving a policy whose `basisField` is not indexed answers `201` with `meta.warnings` (`basis-not-indexed`): the job scans in bounded batches instead of an index range. |
| R7 | **Which records a policy takes.** A record is *due* under a policy when: the policy is `active`; its `basisField` is not null; `basis + retainDays` is before the job's start; `condition` is not false; and, for `anonymize`, `erasedAt` is null. A record due under more than one policy takes the strongest action: `delete` beats `anonymize`. A due record that is **held** (R30) is skipped and counted. |
| R8 | **The job** `core.retention.apply` (core, tenant scope, `runsAs: system`, no parameters, a seeded `scheduled-jobs` row `retention-apply`, 03:35 UTC, `overlap: skip`, `missedRuns: once`) follows p3/04's retention shape: settings read at the run's start, at most `retention.batch-size` × `retention.max-batches` (the shared p3/04 settings) records per policy per run, output `{dryRun, cutoff, policies: [{collection, policy, matched, erased, deleted, anonymized, held, sealed, locked, failed}], remaining}`. Each record is erased by R11's operation in its own `TenantTx` batch. A run that erased anything audits `retention.applied` once per policy (R38). |
| R9 | **Dry-run first.** The setting `retention.policies.dry-run` (platform and tenant scope, a guard setting a PAT cannot change, seeded `true`, as `audit.retention.dry-run`, p3/04 C10) makes a run count and erase nothing. A tenant turns it off after reading a dry run's output. |
| R10 | **A policy is a security-grade change.** Creating an `active` policy, activating one, shortening `retainDays`, changing `action` to `delete`, or changing `condition` or `basisField` is classed as an access change for config plans (spec p2/31 R21, R49: a destructive step, and a git apply needs the signed approval, spec p2/37 R10; the implementer confirms the class for this type, as p2/47 R15 does), needs `CUSTOMIZE_APPLICATION`, and audits `retention-policy.changed`. Deactivating or lengthening one is not destructive. |

### The erasure operation

| # | Rule |
|---|---|
| R11 | **One operation, `erase(record, mode)`**, in the write pipeline (`core-metadata`, a new entry beside `update_if` and `delete_if`), is the only code that anonymizes or erases a user-collection record. It runs in one `TenantTx` of the record's tenant bound to the record's node (rule 4), locks the row (`FOR UPDATE`), and in this order: (1) the **hold check** (R30): held → `held`, nothing written; (2) the **approval lock** (p3/11 `RECORD_LOCKED`): pending → `locked`, retried by the next run; (3) the **seal check** (R43); (4) for `anonymize`, the write (R12); for `delete`, the delete with its cascade (R13); (5) the history scrub (R14); (6) the search removal (R14); (7) the tombstone (R16); (8) the outbox events and the audit rows (R19, R38). All of it commits together or none of it does. It is idempotent: a record already anonymized (`erasedAt` set) or already gone answers `skipped-already`. |
| R12 | **Anonymize writes the record.** Every field gets its effective `erasureAction` (R1): `clear`, `replace`, or untouched (`keep`). The write is a normal pipeline update with the `change source` `ERASURE` (new, beside `API`, `WORKFLOW`, `SYSTEM`), so formulas, rollups, unique constraints and derived fields recompute and the record's `updatedAt` moves, but: validation rules (p2/26), `required`, `immutable`, field-level permission and owner scope are **not** applied to this write (an administrator's authority was checked when the request or policy was created, R21/R5; the job's actor is `Actor::Erasure`, new, carrying the request or policy id), and approval processes (p3/11) do not start. `erasedAt` (R36) is set. The record's version count advances by one `ERASED` version (R14). A write that would change nothing (no classified field has a value) still sets `erasedAt`, so the record reads as erased. |
| R13 | **Delete is today's delete**, through the pipeline, with its cascade (`MASTER_DETAIL` children, `LOOKUP` references per their `onDelete`, p2/30 R9), plus R14's removals instead of a `DELETED` version: a hard erasure leaves no version of the record. A collection with `erasureDeleteAllowed: false` (a collection attribute, default `true`; R44 gives it to the ledger) is never deleted by erasure: the operation anonymizes those records instead and reports `anonymized-instead`. A restrict reference from a record outside the erasure set refuses the delete (`409 IN_USE` for that record, `blocked-in-use`, with the referencing collection named in the report). |
| R14 | **History and search go in the same transaction.** (a) **Versions.** For `anonymize`, every `data_record_version` row of the record has the erased fields' keys removed from `snapshot` (the field-id keyed map, p2/30 D3); `changedFields` keeps field **names**, never values; a version that held no erased field is untouched; then one new version with `changeType` `ERASED` (new, added to `record-version.v1`'s enum) and `changedFields` the erased fields is appended. A client reading an old version sees "Not recorded" for the field (p2/30 R19), never the old value. For `delete`, every `data_record_version` row of the record is deleted (as p9/12 R43 does for a purge), whatever `history.retention.*` says. (b) **Search.** The record's `search_document` rows for the erased fields (all rows for `delete`), its `search_retry` and `search_coverage` rows are deleted, so no reindex brings them back (the indexer reads the row, which is now clear, p2/32 R9). (c) Config history (`record_version`, p1/03) is not touched: a config item holds no subject data (p2/21 R14 refuses `encrypted` on system collections for the same reason). |
| R15 | **Files.** The operation enqueues, through the outbox, the platform event `records.erased` (`kelta.record.erased.<tenantId>.<collection>`, p9/12 R54, which this slice extends: the payload is `{collection, ids (1–500), mode, attachments, request?, policy?, offboarding?}`; `offboarding` and `request`/`policy` are alternatives). kn-files' consumer `kn-files-record-deletes` already does, for `records.erased`, what a `DELETED` change does (p9/12 R47, p6/04 C11): the parent's rows become `DELETING` and their objects are deleted, with no change to its retries. **New:** it acts only when `attachments` is `true`. `attachments` is `true` for `delete`, and for `anonymize` when the policy's `attachments` is `delete` (a subject request: when the request's `attachments` is `delete`, default `delete`). `false` leaves the attachments in place, still readable through the record's own access. |
| R16 | **The tombstone.** One row per erased record in `erasure-tombstones`, a read-only system collection (kind `log`, table `erasure_tombstone`, tenant isolation as p9/12 R53's): `id` (UUIDv7), `collection` (the collection's name, copied), `recordId`, `mode` (`anonymize`, `delete`, `anonymized-instead`), `fields` (the erased field **names**, an array), `request` (a relationship to `erasure-requests`, nullable), `policy` (the policy name, nullable), `erasedAt`, `orgNode`. **It holds no field value.** Unique `(collection, recordId, mode)` (a repeat is `skipped-already`). Reads need `ERASE_PERSONAL_DATA` or `VIEW_SETUP` at a root binding (`root-only`, spec p9/04). Rows are never deleted; the platform's own backup restore replays them (R40). |
| R17 | **Events.** An erased record emits `records.erased` (R15) and **no** `record.changed` event: the stream carries ids, never a value, so erasure does not itself leak. The previous `record.changed` events still in `KELTA_RECORDS` (24 hours, `events.stream.kelta-records.max-age-ms`) and in a consumer's queue are not rewritten: R39 states the bound. A module with its own copies subscribes to `records.erased` (R19). |
| R18 | **The `users` collection** is the one place an anonymized record already exists (p1/06 R18, p9/12 R49: `status` `ANONYMIZED`, personal attributes null, kn-identity's credentials and sessions removed, R50). The erasure operation on a `users` record does exactly that function and then R14's scrub, and refuses (`409 ERASURE_USER_ACTIVE`) a user who holds a platform-admin grant, is `SERVICE`, or is the requester; deleting a user is not offered (their id stays in `createdBy`/`updatedBy` stamps and the audit log). This slice does not redefine anonymization of a user. |
| R19 | **What the platform cannot reach.** A module's own store, an external system, a cached email or a downloaded file is the module's or the tenant's. The platform's duty ends at telling them: `records.erased` is the event, and a module's install may consume it (p4/05). `erasure-requests` reports which surfaces the platform erased and which it only announced (R26). |

### Subject requests

| # | Rule |
|---|---|
| R20 | **The erasure set** of a subject S (a record of collection C) is computed by a pure function in `core-metadata` (`erasure::plan`): S; then every record that references the set through a reference field of its collection, following **`erasure-rules`** (R24) with these defaults when a collection has no rule for that field: a `MASTER_DETAIL` child belongs to the set (it is part of its parent); a `LOOKUP` referencer does **not** (it holds an id, which after S is anonymized names nothing personal, and after S is deleted the lookup's own `onDelete` applies). The walk follows the set transitively to depth `erasure.max-depth` (seeded 5, 1–10) and is bounded by `erasure.max-set-size` (seeded 100 000, 100–1 000 000): a larger set is `409 ERASURE_SET_TOO_LARGE`, and the requester narrows it with rules or runs it in parts. |
| R21 | **`POST /api/erasure-requests`** (JSON:API; a system collection `erasure-requests`, kind `data`, tenant table) takes the relationship `subject` as two attributes `subjectCollection` (a collection name, `x-kn-ref` to `collections`, `onDelete: restrict`) and `subjectId` (a UUID), `mode` (`anonymize` or `delete`), `reasonKey` (an `x-kn-ref` to the catalog `erasure-reasons`, seeded `subject-request`, `consent-withdrawn`, `regulator`, `other`; a tenant adds more), `attachments` (default `delete`), and an optional `note` (at most 500 characters; it must hold no personal data, and is stored in clear). It needs `ERASE_PERSONAL_DATA` (R41) **at a binding that reaches the subject's node** and a signed-in session (`amr: oidc`, as p9/12 R58). The answer is `201` with `status` `PLANNING`; a job `core.erasure.plan` computes R20 and moves the row to `PLANNED` (`counts`: per collection `records`, `held`, `sealed`, `outsideReach`, `blockedInUse`, and `blockers`, a list of `{collection, reason}` with no ids beyond the first 20). |
| R22 | **Reach.** The plan is computed at the requester's binding (p9/03): a record outside the requester's reach is `outsideReach`, is left alone, and makes the request end `PARTIAL` rather than `COMPLETED` (R25). A root binding reaches every node. A subject that does not exist, or that the requester cannot see, is `404` (the same answer, never a probe); a collection with `treeScope: tenant` is reached at the root only. |
| R23 | **Confirm.** `PATCH /api/erasure-requests/{id}` with `status` `CONFIRMED`: only from `PLANNED` (compare-and-set), only by the requester or another holder of `ERASE_PERSONAL_DATA` in a signed-in session, with `confirmCounts` equal to the plan's total (a stale plan, because the set changed, is `409 ERASURE_PLAN_STALE` with a fresh plan queued). It sets `notBefore` = now + `erasure.grace-days` (seeded 0, 0–90, tenant scope). `status` `CANCELLED` is allowed from `PLANNING`, `PLANNED`, `CONFIRMED` (before `notBefore`); never once `RUNNING`. A tenant that wants a second person's approval attaches an approval process (p3/11) to `erasure-requests`: its update to `CONFIRMED` is then held like any record update, and nothing else in this spec changes. |
| R24 | **`erasure-rules`** is a config type with natural key `collectionId:referenceField`, a master-detail child of `collections`, `CUSTOMIZE_APPLICATION`: `collectionId`, `referenceField` (a `LOOKUP` or `MASTER_DETAIL` field of the collection; `400 reference` otherwise), `action` (`include`, `exclude`), nothing else. `include` pulls the referencing record into the set of any erasure that reaches its referent (a note about a person, an activity logged against a customer); `exclude` keeps a `MASTER_DETAIL` child out of it (rare: a child that is not personal). The record then follows its own collection's field behavior (R1), `anonymize`, or the request's `delete`. A rule is a security-grade change (R10's class). |
| R25 | **Run and report.** At `notBefore` the job `core.erasure.execute` moves `CONFIRMED → RUNNING` (compare-and-set), then erases the set in dependency order (children before parents, so a restrict reference inside the set never blocks) with R11, in pages, resumable from a stored cursor after a crash. Per record it stores an `erasure_request_item` (`request`, `collection`, `recordId`, `outcome`, `at`; ids only, no value). Outcomes: `erased`, `anonymized-instead`, `skipped-already`, `held`, `sealed`, `locked`, `blocked-in-use`, `outside-reach`, `failed`. The request ends `COMPLETED` when every item is `erased`, `anonymized-instead` or `skipped-already`; `PARTIAL` when some are `held`, `sealed`, `locked`, `outside-reach` or `blocked-in-use` (a later `POST /api/erasure-requests` for the same subject, or a retry `PATCH` to `CONFIRMED` from `PARTIAL`, runs only those); `FAILED` on an internal error after the job's retries (`kn jobs` shows them, p3/04). Transitions are compare-and-set. |
| R26 | **The report** is the request row's attributes: `status`, `counts` (per collection and outcome), `surfaces` (an object: `record`, `history`, `search`, `files`, `events`, `modules`, `audit`, `emailLog`, `flowRuns`, `generatedDocuments`, `exports`, each `erased`, `announced` (events published, a module's to act) or `retained` with `retainedUntil` or `retainedBy` naming the setting that bounds it: e.g. `flowRuns: retained, retainedBy: flows.log-retention.max-age-days`, `emailLog: retained, retainedBy: notify.log-retention.max-age-days`, `audit: retained (ids and field names only)`), the times of each step and `requestedBy`, `confirmedBy`. The report holds no field value and no record id beyond the subject's and the first 20 blockers. It is the answer a regulator is shown; it is never deleted. |
| R27 | **Who sees it.** `GET /api/erasure-requests[/{id}]` and `/api/erasure-tombstones` need `ERASE_PERSONAL_DATA` or `VIEW_SETUP` at a root binding, and `erasure-request-items` (`GET /api/erasure-requests/{id}/items`) the same. Every write and read is tagged `root-only` (spec p9/04) except as R22's reach says for the plan; the agent tier is `never`, reason `refused` (an erasure is a person's act, spec p8/04 R4). Another tenant's request is `404`. |

### Legal holds

| # | Rule |
|---|---|
| R28 | **`legal-holds`** is a system collection (kind `data`, tenant table, not a config type: placing one must not need a plan or a git apply). Attributes: `name` (1–200), `reason` (text, at most 2000, no personal data by convention), `scopeType` (`subject` or `collection`), `subjectCollection` and `subjectId` (with `subject`), `collection` (with `collection`) and an optional `condition` (a boolean formula over that collection's fields: only matching records are held), `freezeUpdates` (default `false`), `suspendAuditRetention` (default `true`), `status` (`ACTIVE`, `RELEASED`), `expiresAt` (optional), `placedBy`, `placedAt`, `releasedBy`, `releasedAt`, `releaseNote`. A hold is never deleted. |
| R29 | **Who.** Placing, changing and releasing a hold need `MANAGE_LEGAL_HOLDS` (R41; a duty apart from `ERASE_PERSONAL_DATA`, so the person who erases is not the person who can lift a hold) in a signed-in session, and each audits (R38). A hold is placed at the root binding only (`root-only`): it spans nodes. `expiresAt`, when reached, releases the hold with `releasedBy` `system` and the same audit; a release never needs a reason beyond the optional `releaseNote`. |
| R30 | **A record is held** when an `ACTIVE` hold matches it: a `collection` hold whose collection is the record's and whose `condition` is true or absent; or a `subject` hold whose subject is the record, or whose subject the record reaches by following its reference fields **upward** (a child to its parent, a note to the person it is about) to depth `legal-hold.max-depth` (seeded 5, 1–10). The check reads the `legal_hold` rows through the transaction (one indexed probe per operation: `(tenant_id) WHERE status = 'ACTIVE'`); there is **no hold cache or registry** (rule 3), so a hold is in force from its commit on every pod. |
| R31 | **A hold blocks every erasure and every delete.** A held record is skipped by R11 (`held`), by the retention job (counted), by a subject request, by an org-node purge (R45), and a user's or a flow's delete is `409 RECORD_ON_HOLD` (a conflict like `RECORD_LOCKED`, answered after the owner scope's `404` and before the stale-write `412`; `meta.hold` is the first matching hold's `name`, never its reason). A bulk delete or a cascade that would delete a held child is refused as one write and rolls back (as p2/47 R11). `Actor::Platform` infrastructure writers touch no tenant record through the pipeline and are exempt, as p2/47 R11. |
| R32 | **`freezeUpdates: true`** also refuses every update of a held record with `409 RECORD_ON_HOLD`, except a write by a caller who holds `MANAGE_LEGAL_HOLDS`. The default `false` lets business go on while a record is preserved: every change is in history, which R33 keeps. |
| R33 | **A hold preserves history, search and audit.** While a record is held: the history retention job (`core.history.retention`, p3/04 C11) skips its versions, including the "beyond `max-versions-per-record`" pass; and while any `ACTIVE` hold with `suspendAuditRetention: true` exists in the tenant, `core.audit.retention` does not run for the tenant (its output says `held: true`, it counts nothing; the coarse switch is §5 Q4). Both resume when the last such hold is released. |
| R34 | **Concurrency.** Placing a hold takes a shared advisory lock `legal-hold` of the tenant in the **exclusive** mode, and R11 takes it in the shared mode for the length of its transaction, so a hold placed while an erasure is writing waits for that transaction, and an erasure that starts after the hold commits sees it (R30). |
| R35 | **Visibility.** A hold's existence is not served on a record: a record `GET` never says it is held (a held record's owner learns nothing about an investigation). A caller sees `409 RECORD_ON_HOLD` only on an attempt to delete or (if frozen) update, with no reason. `GET /api/legal-holds[/{id}]` need `MANAGE_LEGAL_HOLDS` or `VIEW_SETUP` at a root binding. |

### After erasure

| # | Rule |
|---|---|
| R36 | **`erasedAt`** is a system field on every user collection (a nullable `timestamptz` column, added at collection creation and by the one migration for existing ones; `systemMaintained`, read-only, served as `erasedAt`, filterable with `isnull`). It is set only by R12. An anonymized record is still `200` on `GET`; its cleared fields are null (or their replacement), `erasedAt` shows when. A deleted record is `404` as today. List views and charts treat anonymized records as ordinary rows: a tenant filters them with `filter[erasedAt][isnull]=true`. |
| R37 | **Writes to an erased record.** An update that sets a field the erasure cleared or replaced to anything but its current value is `409 RECORD_ERASED` (the person's data is gone; new data is a new record). Updates to other fields are unaffected. A **create** that names a subject whose erasure tombstone exists is not blocked: a person can come back. |
| R38 | **Audit.** New entries in the `event-types` catalog (p2/11, kn-protocol's catalog first; category `erasure`, tenant scope; they name ids, field names, counts and statuses, never a value): `erasure-request.created`, `.planned`, `.confirmed`, `.cancelled`, `.completed`, `.partial`, `.failed` (target `erasure-request`), `legal-hold.placed`, `.changed`, `.released` (target `legal-hold`; details: scope type, collection name, flags; the reason is **not** in the event), `retention-policy.changed`, `erasure-rule.changed` (category `config`, as `seal-rule.changed`), and `retention.applied` (per policy per run: counts). A **per-record** erasure writes the tombstone (R16), not an audit event: a retention run can erase a million rows. Audit rows are written in the operation's transaction (p2/11 C4). |
| R39 | **The bounds, stated.** After an erasure commits: the row, versions, search documents and attachments are gone (attachments within kn-files' consumer lag and its `DELETING` window, p6/04 C11); `record.changed` events already published stay in `KELTA_RECORDS` for at most `events.stream.kelta-records.max-age-ms` (24 hours seeded) and in a durable consumer until acknowledged; flow runs and steps whose state holds a value stay until `flows.log-retention.*` (p3/04); the email log until `notify.log-retention.*`; generated documents (p6/12) and bulk-job result files until their own retention; the audit log keeps ids and counts only (p2/11; R38) and, for fields it must keep, the personal members of an old row are redacted by R46. The report (R26) shows each. A tenant that must erase faster lowers those settings; the platform does not rewrite another subsystem's log. |
| R40 | **Backups and restores.** The platform cannot edit a backup. Instead the tombstones (R16) are the durable ledger: `kn erasure reapply [--tenant <slug>]` (an operator command, run by the restore runbook **before** a restored database serves traffic) reads every tombstone and re-applies R11 to any row of a restored database that exists again (`anonymize` tombstones: clear the fields again; `delete`: delete again). It is idempotent, prints ids and counts only, and fails (exit `1`) if a tombstone's collection or field no longer exists (so a restore from before a schema change is noticed). `kn serve` does not start a tenant's restored data without it (a `migrate` step compares the newest tombstone's time with the newest row's `erasedAt`; to confirm: it may be an operator checklist item rather than code if the comparison is not exact). A database backup older than the retention of a tenant's erasure is therefore a restore risk only until the command has run. |
| R41 | **Permissions.** Two new system permissions (catalog `permissions`, `setupGrade: true`, `dataActions` empty, `delegationGrantable: false`, `serviceGrantable: false`, held by no seeded profile except System Administrator for the first): `ERASE_PERSONAL_DATA` ("Erase or anonymize personal data on request") and `MANAGE_LEGAL_HOLDS` ("Place and release legal holds"). Neither is implied by `MODIFY_ALL_DATA`. |
| R42 | **Quotas and limits.** A tenant has at most `erasure.max-open-requests` requests not `COMPLETED`, `CANCELLED` or `FAILED` (seeded 5, 1–100) and at most `legal-hold.max-active` active holds (seeded 100, 1–10 000): over either is `409 QUOTA_EXCEEDED` with `meta.setting`. |

### Interplay

| # | Rule |
|---|---|
| R43 | **Seal rules (p2/47).** A seal rule binds erasure like any write (p2/47 R11), with one rule: **a seal never blocks personal-data erasure unless it says so.** `seal-rules` gains `allowErasure` (boolean, default `true`): when `true`, R11's anonymizing write is allowed through a matched seal rule for the fields it clears (and only those: a seal's other protection still holds, `erasedAt` and the `ERASED` version aside); when `false` the record is `sealed` (R25) and stays until the rule changes. A **delete** erasure of a sealed record is judged as an ordinary delete is (p2/47 R7, R9): refused (`sealed`) unless the requester holds the `overrideBy` permission of every matched rule whose `operations` include `delete`; `allowErasure` does not widen a delete. So a policy that deletes sealed records works only for a requester who holds the override, and a retention job (which holds none) anonymizes sealed records and leaves their deletion to a person. This amends p2/47 R1 (one attribute) and R7; its status line says so. |
| R44 | **The ledger (p10/04).** Records of a ledger collection are never deleted by erasure (R13's `erasureDeleteAllowed: false`, which p10/04's collection kind forces and refuses to change): a `delete` request or policy **anonymizes** them (`anonymized-instead`), which clears only classified fields and `replace`s others the tenant listed, and **never** changes an amount, an account, a currency, a date, a group id or a series number. The one write p10/04's append-only rule admits to a ledger entry is R12's `ERASURE` change source, recorded with R14's `ERASED` version. A ledger collection therefore holds personal data only in fields the tenant classified (a counterparty name, a memo); where a tenant holds none, an erasure of a subject reaches the ledger and changes nothing. To confirm with p10/04's author: the `ERASURE` write source, and the `erasureDeleteAllowed` forced to `false`. |
| R45 | **Org-node purge (p9/12).** p9/12 R40's pre-check of the purge gains a blocker: any `ACTIVE` legal hold that matches a record at the subtree (R30), or a `subject` hold whose subject sits in the subtree, is a blocker of kind `legalHold`, naming the hold's `name` (no reason) in `blockers`, and the purge stays `PURGE_BLOCKED` until the hold is released (p9/12 R45's resume, by the requester). A purge's own record removals are R14's: that slice's R43 and R44 are the same removals, so the two share one implementation (`core_metadata::erasure::remove_history_and_search`), and p9/12's `records.erased` event is the one R15 extends. |
| R46 | **The audit store (p10/19).** An audit row keeps ids and field names (p2/11), but four members of an event hold personal data: `actorLogin`, `clientIp`, `userAgent` and `targetName`, and a `details` member an event type's `detailsSchema` marks `x-kn-personal`. When a user is anonymized (R18) or a subject erased for a `users`-class subject, p10/19's redaction runs on the rows whose `user_id` or `actor_id` is that user, replacing those members with their commitments, so the chain still verifies (p10/19 R9). The erasure operation calls it in the same transaction for a `users` subject; for any other subject, audit rows hold no personal member (their `target` is an id), and nothing runs. |
| R47 | **Envelope keys (p10/18).** Per-subject erasure is anonymization, not key destruction. Destroying a tenant's data keys (p10/18 R30) is the separate, tenant-wide, irreversible shredding of every protected value of a tenant, and is not an erasure request. A protected (`encrypted`) field cleared by R12 is set to NULL (its column), and carries no ciphertext in any version (p2/21 A5). |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | A delete leaves no history of a record when it is an **erasure**; an ordinary delete still keeps versions (p2/30 R8). | yes | The jobs differ: a user deleting a draft wants an audit trail; a regulator wants it gone. Erasure is the explicit operation for the second. |
| C2 | `classification` becomes enforceable: it picks a field's default `erasureAction`. `pii` is no longer "reported only" (p2/21 C8). | yes | The first consumer p2/21 R15 promised. |
| C3 | New field attributes `erasureAction`, `erasureReplacement`; a new collection attribute `erasureDeleteAllowed`; a new system field `erasedAt`; a new `change source` `ERASURE`; a new `changeType` `ERASED`. | yes | R1, R13, R36, R12, R14. |
| C4 | New refusals `409 RECORD_ON_HOLD`, `409 RECORD_ERASED`, `409 ERASURE_SET_TOO_LARGE`, `409 ERASURE_PLAN_STALE`, `409 ERASURE_USER_ACTIVE`, `400 ERASURE_REQUIRED_FIELD`. | yes | One code per refusal a client can act on. |
| C5 | `records.erased` (p9/12) is extended with `mode`, `attachments`, `request`, `policy`; kn-files acts on `attachments`. | yes (event contract) | One event family for both erasures. |
| C6 | Retention is data (`retention-policies`), defaulting inert (`active: false`) and dry-run on (R9). | yes | Rule 1; a destructive job must be opted into twice. |
| C7 | `seal-rules` gains `allowErasure` (default `true`). | yes | A seal must not outlive the law that says personal data goes. R43. |
| C8 | A legal hold is a record, not a flag on one collection's row; it holds across erasure, delete, history and audit retention. | yes | R28–R33. |
| C9 | Soft delete is not built (§5 Q1). | no | Hard delete with erasure and holds covers every job in the requirement; a tenant that wants "archived" uses a lifecycle state. |
| C10 | Seven settings with seeded defaults (`retention.max-policies-per-collection`, `retention.policies.dry-run`, `erasure.grace-days`, `erasure.max-set-size`, `erasure.max-depth`, `erasure.max-open-requests`, `legal-hold.*`) and one job row `retention-apply`; two job types. | yes | Rule 1. |

## 4. Not ported

Nothing. Today's Kelta has no erasure, retention policy or hold to port. `core.identity-data.anonymization`
(`later` in the inventory) is the user case of R18 and is delivered by p9/12 R49; this slice does
not change it.

## 5. Open questions

For Craig. Each has my recommendation.

1. **Soft delete.** The requirement lists "soft delete vs hard delete vs anonymization". *Recommend
   no platform soft delete* (C9): it adds a filter to every read, a restore path, unique-constraint
   and reference semantics, and a second kind of "gone" that erasure would have to chase. A tenant
   models "archived" with a lifecycle state (p10/01) and a view filter; a deleted record is gone,
   and history already lets an admin read what it held (p2/30) until an erasure removes it.
2. **A second approver for erasure.** R23 leaves it to p3/11's approval on `erasure-requests`, so a
   tenant opts in with data. *Recommend that, with no platform default*: some tenants have one
   compliance officer. A setting `erasure.require-second-confirmer` could force it; not built now.
3. **Should a hold's existence be hidden from a record's reader?** R35 hides it (a held record's
   owner is not told). *Recommend hiding*: the refusal on delete says only `RECORD_ON_HOLD`. A tenant
   that wants a visible flag adds a field a flow sets when it places a hold.
4. **The audit-retention switch is coarse** (R33): any `ACTIVE` hold with `suspendAuditRetention`
   stops audit retention for the whole tenant. *Recommend accepting that*: it is safe and simple,
   audit rows are small, and a finer rule needs per-row targeting against dynamic holds. A hold
   sets `suspendAuditRetention: false` to opt out.
5. **Erasure and `freezeUpdates` on the requester.** R32 lets a `MANAGE_LEGAL_HOLDS` holder update
   a frozen record. *Recommend yes*: the person who placed the hold must be able to correct it;
   everything is in history.
6. **Module acknowledgement.** R19 announces and does not wait for a module's copy to go. *Recommend
   no acknowledgement in v1*: the report says `announced`; a module that must be erased before a
   request completes is a module's own status endpoint in a later slice.
7. **Seal default.** R43's `allowErasure: true` default lets erasure pass a seal. *Recommend true*:
   an issued-invoice seal exists to stop edits to amounts, and erasure of the buyer's personal
   fields must still work after retention ends; a tenant sets `false` where an anonymizing write
   would break a legal record's integrity.
8. **Where retention basis comes from for lifecycle states.** R5 takes a date field. A lifecycle
   (p10/01) records transitions as rows; basing a policy on "entered the `closed` state" needs
   p10/01's timestamp. *Recommend a date field a lifecycle transition writes*, until p10/01 says
   otherwise.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1–R3 | `erasure.spec.ts › effective erasure behavior comes from classification and overrides`; `› a required field without a replacement refuses to be cleared`; `› a secret cannot be kept`; `core_metadata::checks::tests::erasure_attributes_are_validated` | `acceptance/api` (black-box); kn-core unit |
| R4 | `erasure.spec.ts › erasure attributes change after creation and show in the definition` | black-box |
| R5, R6 | `retention-policies.spec.ts › the config type, its limits and its references`; `› a system collection takes none`; `› an unindexed basis warns` | black-box |
| R7 | `retention-policies.spec.ts › due means basis plus days, condition, not yet erased; delete beats anonymize`; `core_metadata::erasure::tests::due_selection` | black-box; kn-core unit |
| R8, R9 | `retention-policies.spec.ts › a dry run counts and erases nothing; the output has the shared shape`; `kn_core::records_it::retention::apply_bounds_per_policy` | black-box; kn-core DB |
| R10 | `retention-policies.spec.ts › activating or shortening a policy is a destructive plan step`; `acceptance/config › retention-policies plan` | black-box |
| R11 | `erasure.spec.ts › one transaction: a failure leaves the record, its versions, search and tombstone untouched`; `kn_core::records_it::erasure::rolls_back_as_one`; `::second_run_is_skipped_already` | black-box; kn-core DB |
| R12 | `erasure.spec.ts › anonymize clears classified fields, keeps the rest, skips rules and field permissions, bumps one ERASED version`; `core_metadata::pipeline::tests::erasure_write_skips_rules_and_required` | black-box; unit |
| R13 | `erasure.spec.ts › delete cascades as a delete does, leaves no version, and refuses a restrict reference from outside`; `› a collection with erasureDeleteAllowed false is anonymized instead` | black-box |
| R14 | `erasure.spec.ts › old versions lose the erased field; a deleted record has no history`; `› no search hit finds an erased value, before or after a reindex`; `kn_core::records_it::erasure::history_scrub_keeps_changed_field_names` | black-box; kn-core DB |
| R15 | kn-files DB `consumer::it::records_erased_acts_only_when_attachments_is_true`; `erasure.spec.ts › attachments are deleted when asked and kept otherwise` | kn-files DB; black-box |
| R16 | `erasure.spec.ts › a tombstone holds ids and field names, never a value, and is unique`; `kn_core::records_it::erasure::tombstones_hold_no_value` (sentinel) | black-box; kn-core DB |
| R17 | `kelta-events.spec.ts › an erasure emits records.erased and no record.changed`; `acceptance/platform` | black-box |
| R18 | `erasure.spec.ts › erasing a user is anonymization and refuses a platform admin, a service user and the requester`; reuses p9/12's `an_assignment_granted_elsewhere_meanwhile_keeps_the_account` | black-box; kn-core DB |
| R19 | `erasure.spec.ts › the report names what was erased and what was only announced` | black-box |
| R20, R22 | `core_metadata::erasure::tests::plan_follows_master_detail_and_rules`, `::depth_and_size_bounds`; `erasure.spec.ts › a subject outside the requester's reach is 404; records outside it are reported` | kn-core unit; black-box |
| R21 | `erasure.spec.ts › a request plans, then needs confirmation; a PAT is refused; the note holds no value in the audit` | black-box |
| R23 | `erasure.spec.ts › a stale plan is 409; grace delays the run; a cancel works until it runs`; `› an approval process on erasure-requests holds the confirm` | black-box |
| R24 | `erasure.spec.ts › an include rule pulls in a lookup referencer; an exclude keeps a child out` | black-box |
| R25 | `erasure.spec.ts › the run ends COMPLETED or PARTIAL and a retry runs only the rest`; `kn_core::records_it::erasure::resumes_from_the_cursor_after_a_crash` | black-box; kn-core DB |
| R26 | `erasure.spec.ts › the report has a surface entry with its retention setting for every kept surface` | black-box |
| R27 | `acceptance/authz › erasure reads and writes are root-only and agent-refused`; kn-protocol lint | authz; protocol |
| R28, R29 | `legal-holds.spec.ts › a hold is placed, changed and released with MANAGE_LEGAL_HOLDS in a session; one past expiresAt releases itself` | black-box |
| R30 | `legal-holds.spec.ts › a collection hold with a condition holds only matching records; a subject hold holds the subject and its children`; `core_metadata::erasure::tests::held_by_walking_up_references` | black-box; unit |
| R31 | `legal-holds.spec.ts › a held record's delete is 409 RECORD_ON_HOLD; erasure, retention, a bulk delete and a cascade skip or refuse it`; `kn_core::records_it::holds::platform_infrastructure_is_exempt` | black-box; kn-core DB |
| R32 | `legal-holds.spec.ts › freezeUpdates refuses updates except by a hold manager` | black-box |
| R33 | `legal-holds.spec.ts › history retention skips a held record; audit retention does not run while a hold suspends it`; `kn_core::records_it::retention::history_skips_held_versions` | black-box; kn-core DB |
| R34 | `kn_core::records_it::holds::a_hold_placed_during_an_erasure_waits_and_a_later_erasure_sees_it` | kn-core DB |
| R35 | `legal-holds.spec.ts › a record read never says it is held` | black-box |
| R36, R37 | `erasure.spec.ts › erasedAt is set and filterable; writes of an erased field are 409 RECORD_ERASED; a create for an erased subject succeeds` | black-box |
| R38 | kn-protocol `schemas/events/examples/audit.erasure-request.*.json`, `audit.legal-hold.*.json`, `audit.retention.applied.json` validate; `erasure.spec.ts › audit events hold no value and no reason` | protocol; black-box |
| R39 | `docs` check: the generated report's `retainedBy` names resolve to settings (`core_metadata::erasure::tests::retained_by_names_exist`) | kn-core unit |
| R40 | `kn_core::erasure::cli::it::reapply_clears_a_restored_row_and_is_idempotent`; `::fails_on_a_missing_field` | kn-core DB |
| R41, R42 | `acceptance/authz › the two permissions are not implied by MODIFY_ALL_DATA`; `erasure.spec.ts › the open-request and hold quotas` | authz; black-box |
| R43 | `seal-rules.spec.ts › erasure passes a seal with allowErasure true, is sealed with false`; `erasure.spec.ts › a delete of a sealed record needs the override permission` | black-box (shared with p2/47) |
| R44 | `ledger.spec.ts › erasure anonymizes ledger entries and never changes amount, account or series` (case added by p10/04's implementer; this slice supplies `erasure.spec.ts › anonymized-instead`) | black-box |
| R45 | `offboarding.spec.ts › a legal hold blocks the purge until it is released`; kn-core DB `authz_it::offboarding_purge::hold_blocks_at_the_start` | black-box; kn-core DB |
| R46 | `audit-chain.spec.ts › anonymizing a user redacts audit rows and the chain still verifies` (p10/19) | black-box |
| R47 | `erasure.spec.ts › an encrypted field is null after anonymize and no version holds its ciphertext` | black-box |
| C1–C10 | the cases of their rules; kn-protocol `errors.yaml` check for the six new codes | protocol |

Every rule in §2 and every change in §3 has a test above before the slice is built.

## 7. Contracts touched

kn-protocol: `schemas/config/types/retention-policies.v1.schema.json` and `erasure-rules.v1`
(new), `fields.v1` (`erasureAction`, `erasureReplacement`), `collections.v1`
(`erasureDeleteAllowed`) and its children list, `seal-rules.v1` (`allowErasure`), the system
collections `erasure-requests`, `erasure-request-items`, `erasure-tombstones`, `legal-holds` and the
`erasure-reasons` catalog (`metadata/system/collections/*.json`, `records/erasure-reasons.json`), the
OpenAPI components, `schemas/metadata/record-version.v1.schema.json` (`ERASED`, `ERASURE`),
`errors.yaml` (the six codes), `schemas/events/event-types.v1.yaml` (the entries of R38, with
`examples/audit.*.json`), the `records-erased.json` example and schema of p9/12 (R15's members), the
permissions `ERASE_PERSONAL_DATA` and `MANAGE_LEGAL_HOLDS` (`metadata/system/records/permissions.json`),
the platform `setting-definitions.json`, `job-types.json` (`core.retention.apply`,
`core.erasure.plan`, `core.erasure.execute`) and `scheduled-jobs.json`, and the generated types
(`pnpm generate`). kn-core: migrations (`erased_at` on every user table; `retention_policy`,
`erasure_rule`, `legal_hold`, `erasure_request`, `erasure_request_item`, `erasure_tombstone`), the
`ERASURE` actor and change source, the `erasure` module in `core-metadata`, the hold check in the
pipeline, `kn erasure reapply`. kn-files: the consumer reads `attachments`. kn-sdk-rust: `kn-audit`
catalog entries. kn-shell: setup pages for policies, rules, holds, requests (data-driven views,
p2/41 style). `.github/security-paths.yaml`: the new erasure module, the hold check and their
migration, with spec `p10/08`.

## 8. Docs to update

`kn-core/CLAUDE.md` (package map, test list), `kn-core/docs/config-types.md`, `errors.md`,
`system-collections.md`, `schema.md`, `events.md` (`records.erased` members), `settings.md`,
`kn-core/docs/runbooks/` (a restore runbook that runs `kn erasure reapply`; an erasure and retention
runbook), `kn-files/CLAUDE.md` (the consumer), `.claude/docs/kn-binary.md` (`kn erasure`), the specs
index in `specs/p10/README.md`, p2/47's status line (amended by R43), p9/12's status line (R45, R15),
p2/21's C8 (pii is now enforced), `inventory/features.yaml` (four rows), this status line. A
**security PR**: it changes the write pipeline, adds a permission and a refusal path to deletes, and
erases data for good, so it waits for Craig's review (CLAUDE.md rule 10).

## 9. Implementation outcomes (first piece, 2026-12-16)

- **Admin surface.** `legal-holds` and `erasure-requests` are ordinary writable system collections
  with pipeline hooks (`core-metadata/src/erasure/hooks.rs`), not custom routes: the status
  machine, the quotas (R42), the `ERASURE_NEEDS_SESSION` refusal (a credential other than an OIDC
  session) and the audit run as hooks, and the API, the OpenAPI document and the permission model
  come from the collection definition. `erasure-request-items` and `erasure-tombstones` are
  read-only logs; the tombstone collection maps the `record_tombstone` table (one tombstone table).
- **Jobs sweep.** The plan and execute jobs take no `requestId`: each runs every minute from a
  seeded `scheduled-jobs` row and sweeps the tenant's `PLANNING` and due `CONFIRMED`/`RUNNING`
  requests. The request row and its `erasure_request_item` rows are the cursor, so a crash resumes
  at the last committed page.
- **Hold check** reads `legal_hold` rows through the transaction on every user-collection delete
  and update (no cache, rule 3). A collection hold's condition that fails to evaluate does not
  hold. A subject hold walks up the `LOOKUP`/`MASTER_DETAIL` references to `legal-hold.max-depth`.
- **Seal.** `SealedWrite` gained `erasure`; an anonymizing write passes a rule with `allowErasure`
  and an erasure by a platform writer is bound by the seal like any caller, so a delete of a sealed
  record answers `sealed` (the requester-override path of R43 is not built).
- **Ledger.** An anonymize of a ledger entry sets `kn.erasure_write` (kn-db `TenantTx::erasure_write`)
  and the append-only trigger lets that one `UPDATE` through; a `delete` erasure of a ledger is
  `anonymized-instead` (`erasureDeleteAllowed` is forced false on a ledger).
- **Tombstone.** An anonymize inserts a `record_tombstone` row with `erasure_mode` `anonymize`; a
  delete's p10/17 tombstone gets the proof columns. Analytics' "deleted" source skips the
  `anonymize` rows.
- **Writer.** `PlatformWriter::ERASURE` is held by `kn-core/src/erasure_jobs.rs` only (scan-pinned).

## 9a. Implementation outcomes (second pass, 2026-12-16)

- **R1-R3.** `core_metadata::erasure::field_problems` runs in the `fields` validator beside the
  protection checks: `erasureReplacement` only with `replace` and only on a `string` or `text`
  storage field, no more than 200 characters and no longer than `maxLength` with a nil id;
  `keep` on a `secret` is `400`; an effective `clear` (explicit, or by classification) on a
  `required` field is `400 ERASURE_REQUIRED_FIELD` at `erasureAction` with `meta.field`.
- **Seal override (R43).** The confirm hook stores, in `erasure_request.override_permissions`, the
  `overrideBy` permissions of the active seal rules of each collection in the plan that the
  confirmer holds on that collection (from the confirm request's admissions). The execute job passes
  them as `Cause.overrides`; the seal hook accepts them beside the caller's own for a delete
  erasure. A retention job passes none, so it anonymizes a sealed record and never deletes it.
- **Formulas and rollups (R12).** Formula fields are computed on read, so an anonymizing write needs
  no recompute of them; the stored rollups of the record's parents are recomputed by the
  pipeline's rollup stage in the erasing transaction (for a delete too), and its receipts join the
  page's events.
- **R33.** `core.history.retention` takes `held_set` (a collection hold names its whole collection
  whatever its `condition`, which preserves more than the hold needs and never less; a subject
  hold names the subject and every record below it over every reference field, to
  `legal-hold.max-depth`, at most 1 000 000 records, past which the run fails and retries) and its
  record-version selects skip them. `core.audit.retention` reads the active holds with
  `suspend_audit_retention` and answers `held: true` with no deletion.
- **R45.** `blockers::find` takes the settings and adds `{kind: "legalHold", name}` for each active
  hold when a held record sits at a node of S (a collection hold counts when its collection has a
  record in S, its condition not evaluated). A subject hold names itself whenever any held record
  is in S, which can name a hold whose subject lies outside S: the purge is blocked either way
  until the hold is released.
- **R18, R46.** An erasure request on `users` plans one item (no walk), refuses at creation a
  `delete` mode, a platform administrator, a `SERVICE` user and the requester
  (`409 ERASURE_USER_ACTIVE`), and the job anonymizes with the same `users` update p9/12 R49 runs
  (`PlatformWriter::ERASURE` is admitted by the grant-holder hook beside the purge's), then calls
  `audit_chain::cli::redact_in` for the user's rows in the same transaction, writes one
  `audit-row.redacted`, and a tombstone. A user the job finds ineligible (a race) is `failed`.
- **R15.** The `records.erased` payload gains `mode`, `attachments`, `request` and `policy`
  (kn-protocol `records-erased.v1`; `offboarding` is now optional). kn-files acts unless
  `attachments` is `false`. A delete a ledger turns into an anonymization announces `anonymize`.
- **R39.** `finish` writes `erasure::surfaces` into the request's `surfaces`; its `retainedBy` names
  resolve to settings (`erasure::tests::retained_by_names_exist`).
- **R40.** `kn erasure reapply` writes through the store under the root binding
  `kn-core:erasure_reapply` (an operator command, listed with its reason in `scans`). The `migrate`
  comparison of the newest tombstone with the newest `erasedAt` is an operator checklist item in the
  restore runbook, not code (the comparison is not exact).
- **Node binding.** The jobs keep the labelled root binding `kn-core:erasure_jobs`: the reach of
  R22 is decided once, at the plan, at the requester's binding, and a record's node adds nothing to
  a write the root binding already keeps checks on. Recorded in `scans::ROOT_BINDINGS` as a
  background job.
- **Shell.** Seeded data, no code: the route `core.erasure` (setup, `VIEW_SETUP`) with tabs for
  requests, holds, policies and rules (`kn.setup-tabs` holds at most 4), the route
  `core.erasure-tombstones` for the tombstones, and the form, detail and config-editor views its
  rows open.
