# P2.24 — Field-level security and system-maintained fields

> **Status:** 🟢 Built in kn-core (PR #116), kn-protocol (#96, #99) and kn-sdk-web (#49); decisions Q1, Q2, Q3 recorded 2026-11-06. Native fixtures N1–N20 and acceptance A1–A26 passed on a local test stack on 2026-11-06, with `kn` patched to the kn-core branch. No gate run and no `kn` pin yet: kn-identity must take `PlatformWriter::BOOTSTRAP` when it moves its kn-core pin.
> **Repos:** kn-core, kn-protocol, kn-dev, kn-notify's permission metadata; audited consumers kn-sdk-web, kn-shell, kn-identity, kn-edge.
> **Extractor:** root, 2026-11-03; closed by an extractor session, 2026-11-06. The reference Java was read during extraction: a different session must implement this.
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505`.
> **Technical packet:** [the field security contract](24-field-security-contract.md) holds the consumer tables, snapshot proof, disclosure tiers, error precedence, writer ownership, protocol list, fixtures and the audited SHAs. Review record: §9 below.

## 1. Scope

Inventory rows `core.authz.field-level-security` and `core.authz.system-maintained-fields`.
Enforce existing profile field permissions in the same immutable, tenant-scoped Cedar bundle
as slice 14's object permissions, on every built read and write path. Keep the per-profile
hidden and read-only jobs and platform-owned field maintenance. Slice 21's protection is an
independent ceiling: a field grant never makes a server-only value public. Owner scope (25),
masking, groups and shares, search (32), user history (30) and future automation are separate
slices, and each adopts these same typed boundaries when it lands.

Slice 04 stores VISIBLE, READ_ONLY and HIDDEN grants and reports restricted fields in
`/api/me/permissions`; slice 14 deliberately does not enforce them. That map, a client renderer
and post-serialization redaction are not server gates.

## 2. Behavior to keep

| # | Rule | Reference / Next authority |
|---|---|---|
| R1 | No explicit restriction means VISIBLE; READ_ONLY allows read and denies caller writes; HIDDEN denies read and write. A field grant cannot confer collection access. | CerbosPolicyGenerator.java:115–188; Next 04 field-permissions contract. |
| R2 | Apply a resource's own collection and field policy to the primary and every included resource, with typed relationship identity; never infer included policy from the URL parent. A hidden relationship exposes no linkage, related link, count or included traversal. Inverse to-many takes its identity from the child reference field. | CerbosFieldSecurityAdvice.java:108–181; contract §5.2. |
| R3 | Hidden fields are absent, not null or masked placeholders, on list, get, create and update responses and sparse fieldsets. Server-only (21) is always absent, whatever the profile or platform-admin status. | CerbosFieldSecurityAdvice.stripDenied; Next 21 ceiling. |
| R4 | Caller write admission covers create and patch, attributes and relationships, and resolves names before testing them. An allowed object write does not authorize a restricted field. Denial is atomic: no value, history, schema change, outbox event or transactional storage-quota effect commits. Request accounting and admission burns stay with 06 and 18. | CerbosFieldWriteSecurityAdvice.java:36–145; C1. |
| R5 | Hidden fields cannot be predicates, sort keys, group keys, aggregate inputs, relationship traversal or query diagnostics. Read-only fields stay usable for these. | Reference filter and sort gap; Next 03; C2; contract §7. |
| R6 | Every caller-driven consumer uses one bound read scope and write admission, including config, check APIs and metadata history. There is no controller-only advice and no missing-caller allow. | Contract §2, §3. |
| R7 | System-maintained fields are caller read-only even for an administrator, SERVICE principal or PAT. Only a typed platform writer holding that field may write one; absence of a principal or a raw flag is not authority. Ordinary field policy still controls disclosure. | DefaultQueryEngine.java:775–813; C3; contract §3, §9. |
| R8 | Grant and metadata edits, deletion, profile moves, tenant changes and recovery follow 14's fences. A request cannot pair a current policy with a stale definition. Lost or invalid compiled input refuses admission until recovery. | Contract §4. |
| R9 | Error bodies and bounded logs never reveal hidden values, references, defaults, enum options or constraint details. A refusal may name the restricted path the caller itself sent, and never another. | Contract §7. |
| R10 | Realtime stays invalidation-only and never carries a field value or name. History and diff are projected by the reader's current policy over the field's identity at write time, never its current name. A caller restricted on a field of the revert body cannot revert. | Contract §5.4, §5.5. |
| R11 | A write response never echoes the submitted document or the stored row. With collection READ it is projected like a read. Without READ it keeps the normal status and `Location`, and has `type`, `id`, `links.self` and operation receipts such as `meta.identityWork`, with no attributes, relationships, value-bearing meta or `ETag`. Field admission adds no READ prerequisite to a write. | Next 14: create and edit are independent of READ. |
| R12 | An `ETag` is `updatedAt` in base64url, so it follows that field's visibility. A caller who cannot read `updatedAt`, or has no collection READ, gets no `ETag` or `meta.etag`; its `If-Match` is refused `403` and its `If-None-Match` ignored, so neither can test a guessed time. Its plain writes work. | C5; `etag.rs`. |
| R13 | A field grant is refused where no scope can enforce it: a collection with `fieldGrants: false`, which covers the grant collections and closed routes. | p2/19's evaluator rule; contract §1. |
| R14 | No hook or lookup answers from a value the caller cannot read. Each hook declares what it reads, and a write it would answer from a hidden field is not available to that caller. `{id}` cannot match a hidden display field. | Contract §1, §2. |
| R15 | A permission whose route serves a stored copy of a field is lost by a profile that hides that field. | Contract §1 Copies; `VIEW_EMAIL_LOG`. |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | Atomic refusal replaces silent stripping (Q1). | yes | Integrations get an explicit failure rather than a false partial success. |
| C2 | Uniform refusal of hidden-field query operations and transitive derived disclosure. | yes | Reference quarantine admits filter and sort leaks; projecting the final JSON is not enough. |
| C3 | Every supplied system-maintained value is refused, by every caller (Q3), and `PlatformWriter` replaces the public `Actor::Platform` label. | yes | No stored comparison, so no oracle; no ambient trust. |
| C4 | Projection and admission reach every built service, history, config and realtime surface. | yes | Advice-only enforcement misses non-controller paths. |
| C5 | `ETag` and preconditions disappear for a caller who cannot read `updatedAt`. | yes, to that caller only | Today's value decodes to `updatedAt`, defeating a HIDDEN grant. A keyed hash was rejected: Core has no key for it, and only restricted callers need the change. |
| C6 | `fields` rows of hidden fields leave a non-governance caller's reads and definitions. | yes | Definitions carry defaults, options and formulas (contract §6). |

## 4. Not ported

| What | Why / evidence |
|---|---|
| MASKED values, unmask action and masking configuration | Phase 2 re-decision leaves masking later. The visibility type stays extensible; MASKED writes stay refused. |
| ControllerAdvice, permissions-disabled bypass, flat legacy write bodies | Next's in-process typed scope and JSON:API replace these. |
| Flow and scheduler implicit superuser through no caller | C3; flows act as their run's actor (spec p3/06 C5), and a platform job type gets a purpose of its own (spec p3/01 C16). |
| Future search and export endpoints | Their slices adopt the boundary. Contract §2 lists them. User history adopted it in p2/30, keyed by field id, which closes review item 2 for user collections; metadata history stays name-keyed. |

## 5. Decisions

**Craig accepted the three recommendations on 2026-11-06.**

- **Q1: atomic refusal.** A write that supplies a restricted field fails whole with
  `403 FORBIDDEN`. Nothing is silently stripped.
- **Q2: restrictions bind platform admins' record sessions.** An explicit restriction binds a
  platform admin's ordinary record session. Administrative grant editing stays a separate
  authorized action: grant collections carry no field grants of their own (R13), and the
  governance tier (contract §1) sees complete definitions but no hidden value.
- **Q3: every supplied system-maintained value is refused.** That includes an equal value and
  null, for every caller. Craig accepted the changes to create-null, equal-PATCH and
  PlatformAdmin behaviour. Contract §9 lists what clients and built tests must change.

Server-only ceilings and no callerless bypass are security requirements, not product choices.

**Design calls made here, with the choice taken:**

| Call | Choice | Why not the alternative |
|---|---|---|
| Hidden name in a query or body | `403`, not "unknown" `400` | Readers already learn hidden names from `/api/me/permissions`, so equivalence buys nothing, and a `403` is honest. The exception is a caller without READ, which gets one uniform `403` (contract §7). |
| Hidden in `fields[...]` | silently dropped | A saved view should survive a tightened grant. Sparse fieldsets request, not depend. |
| Field restrictions in definitions | removed unless governance tier | Attribute-level omission per row needs a new mechanism; the row filter reuses `ReadScope.rows`, and a governance-tier caller could lift the restriction anyway. |
| Revert | refuse if restricted on any field of the revert set | Refusing only on differing values would compare stored values, which is an oracle. |
| History without a mapping | omit, no backfill | Only staging has such rows; guessing a mapping is default-VISIBLE. |
| Stored copies | permission lost while the field is hidden | Projecting Notify's rows would need a Core field decision per row across repos; a catalog attribute keeps the decision in the bundle. |
| Cascade | stays the caller, with one exemption for the planned reference | A platform writer would skip object checks, against p2/14. Clearing a hidden reference is the consequence of an admitted delete, and failing it would turn a delete into a field oracle. |
| Write race | `FOR SHARE` fence on `authz_revision` and the user's row before commit | A grant or profile move must not be overtaken by a write admitted before it; contract §4 P6, P7 give the cost. |
| Field validated against a hidden field | the triggering field or write is unavailable to that caller | Skipping the check would store invalid data, and answering it discloses the value. Making such fields ungrantable would drop a job p2/04 keeps: hiding `users.email`. |

**No product question remains open.** Contract §11 lists accepted residuals, which Craig may
reopen on review.

## 6. Test map

Every case below is a draft contract, not a runtime result. Black-box fixtures A1–A26 are in
`acceptance/authz/tests/field-security.spec.ts` under `forSlice('p2/24')`; native fixtures N1–N20
are for the implementer. Fixture numbers are those of contract §10.

| Rules / changes | Required tests | Where |
|---|---|---|
| R1, R3 | two profiles, default VISIBLE, READ_ONLY read, HIDDEN omission, no object-access widening | existing cases; N10 |
| R2 | A6, A7, A8 | acceptance |
| R4, C1 | existing atomic cases, A9, A10, A11, A18; N6 | acceptance, native |
| Load | N17 | native |
| R5, R9, C2 | existing query case, A1, A2, A3, A13, A18; N14 | acceptance, native |
| R6, C4 | A14, A16, A21, A22, A23; N8, N11, N13 | acceptance, native |
| R7, C3, Q3 | A12; N8, N9 | acceptance, native |
| R8 | A17; N1, N2, N3, N4, N5, N15, N16 | acceptance, native |
| R10 | A19, A21, A23; N7 | acceptance, native |
| R11 | A4, A5 | acceptance |
| R12, C5 | A20 | acceptance |
| R13 | A15, A25 | acceptance |
| R14 | A5, A22, A24, A25; N18, N19 | acceptance, native |
| R15 | A26; N20 | acceptance, native |
| C6 | A14, A16 | acceptance |
| R3, R5, R6 with 16 and 21 | A13; N12, N14 | acceptance, native |
| C1–C6 | same observable rules on both topologies, no selected skips | the Phase 2 gate, twice from fresh |

## 7. Contracts touched

Contract §8 lists them: Cedar field actions, field and query forms of `FORBIDDEN`, the wording of
`systemMaintained`, `fieldGrantsClosed`, write responses without READ, optional `ETag`, per-caller
definitions and `fieldGrants`. They merge in kn-protocol first. No masking protocol, and no
durable field-value event. p2/03 item 4 (hidden include is "unknown") and the `400` of its
aggregate are superseded by contract §7; the implementer amends p2/03 in the implementing PR.

## 8. Docs to update

Core authorization, query, history and config docs and `CLAUDE.md`, protocol schemas, SDK field
capability guidance, this spec's status line and the inventory rows when the slice turns them
green. Do not mark 04's enforcement or Phase 2 complete from this spec. No tags or releases.

## 9. Review record

**Independent security review.** Eight rounds on 2026-11-06, each by a fresh subagent given these
files and the code at the SHAs of the contract, and none of the extractor's reasoning. Each round
checked the code and tried to break the text. Round eight's verdict: **no blockers, no majors**;
its four minors are closed in the text. Static review only: nothing was built or run.

| Round | Blockers | Closed by |
|---|---|---|
| 1 | P5 not built on record routes; cascade dropping object checks; dependent picklist oracle; history outside D3; bumping writes skipping the fence; `Actor` admission that could not compile | §4 P5, P6; cascade stays the caller; stored-value closure; §5.4; `Admissions` on `Request` |
| 2 | Display-field `{id}` oracle; validators answering from stored values | `lookup` takes the scope; closure by declaration |
| 3 | D2 unprojected; D3 rows readable through writes | D2 takes D3's scopes; writes to D3-removed rows refused. It also rejected `hideable: false` as dropping a job, so hidden fields stay grantable and the trigger closes instead |
| 4 | `global-picklists` merged into definitions | catalogs take `fieldGrants: false` |
| 5 | `SEND_EMAIL` rendering hidden template values | `message-templates` takes `fieldGrants: false` |
| 6 | Notify's email log serving copies of `users.email` | Copies rule |
| 7 | Copies decided where no bundle is read | `principal::read` strips in the request's transaction |
| 8 | none | |

Majors from these rounds are closed in the same sections, or named in contract §11. Three
accepted-cost items change who can do what, so they are for Craig's review: a profile that hides
`users.email` loses the email log and cannot edit `username`; a caller with no READ cannot update
`users`; a field grant on a catalog or on `message-templates` is refused.

**Validation (2026-11-06, this worktree).** `tsc --noEmit` on the authz suite passes, and
`playwright test --list` discovers all 26 cases under `KN_SLICES=p2/24`. `verdict.mjs validate`,
`verdict.mjs counts`, `milestone.mjs counts` (frozen identities unchanged) and
`inventory/gen/check.py` pass. Gate `npm test` has one local failure, `sdk-node-probe`, in a file
this change does not touch, on Node 22 where CI uses 24. No live API, Cedar, SQL or fault case has
run. Approval is not claimed: Craig's merge of this PR is the approval.
