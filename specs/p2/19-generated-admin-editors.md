# P2.19 — Generated administration editors

> **Status:** Built 2026-11-07 (implementer session, Craig's overnight authorization of 2026-11-06); the open rows of §10 closed 2026-12-06 (built, or re-scoped with the reason in §10 → Closed 2026-12-06). R6's diff presence stays an accepted risk. Spec approved 2026-11-04: history option A (VIEW_SETUP + current READ). Independent technical/security SPEC review closed at `263bef075b06e8e3ad1f7cab1d9e84ef24b87d78`.
> **Repos:** kn-core, kn-protocol, kn-sdk-web, kn-shell, kn-dev.
> **Extractor session:** root orchestration, 2026-11-03. This session read reference Java and must not implement this slice.
> **Implementer session:** a distinct session is required.
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505`.

## 1. Scope

Inventory row `core.audit.setup-audit-trail`, plus the generated-editor work explicitly
assigned to19 in the Phase 2 plan. The inventory's complete status describes the reference,
not this Next implementation.

Build reusable, information-dense administration experiences from08's generated schemas:
config lists/forms, provenance, version history/diff/revert, a cross-collection setup audit
trail, schema-driven settings with quota usage, dependency-graph data dictionary, generated
setup navigation per config type and platform-admin tenant management. Every screen is a block
on a seeded view of area `setup` (spec p2/41, which replaces "setup pages" here): blocks live in
`kn-shell/mfe/setup/`, and shared controls live in the SDK rather than copied per page.
Depends on08,09,09a, existing settings/quotas and tenant APIs; its seeded screens also need29,
its server half and blocks do not. It does not implement menu
editing22, route mutation33, security audit11, user-record history30 or config apply31.

Reference paths below use `UI/` = `kelta-ui/app/src/pages/`, `W/` =
`kelta-worker/src/main/java/io/kelta/worker/`.

## 2. Behavior to keep

| # | Rule | Reference / Next source |
|---|---|---|
| R1 | Discover config types and use the published schema, display metadata and read-only capabilities for each type. A newly registered config type gets an editor and setup entry without another page component or switch statement. | Approved08 schema/editor contract; Phase 2 row19. |
| R2 | Lists use shared dense tables with explicit loading, empty and error states, server pagination, stable item identity and visible provenance/modified indicators. Failures never masquerade as an empty result. | UI shared admin pages; user's enterprise-worker density requirement. |
| R3 | The form uses shared JsonSchemaForm and08's schema vocabulary: enums, required values, nested objects, references by natural key, derived/read-only fields and schema-from settings. It shows field errors at their paths and preserves unsaved input after failed validation/network requests. | Approved08; generic forms are the deliberate replacement for hand-authored editors. |
| R4 | Read-only types/items cannot be mutated. UI controls reflect capabilities, while every write is independently authorized and validated by the existing server pipeline. A client-modified schema/capability cannot bypass permission, seeded-item or system-field rules. |08 readOnly/provenance;14 authorization. |
| R5 | Saving/editing/deleting uses the common write pipeline and optimistic concurrency. A stale form or revert is refused without overwriting intervening edits; the UI offers reload and preserves the draft for comparison. Natural keys and foreign references are resolved generically, never by a per-type browser lookup algorithm. | p1/03 write/history contract;08 natural-key item form. |
| R6 | Per-item history shows actor, the recorded transaction timestamp of committed history (not a commit-time clock), operation and versions newest first. A version comparison displays additions/removals/changes accurately, including actual stored presence/null and arrays, without inventing distinctions lost by08 top-level null-elision. Revert creates a new version through the normal pipeline and never rewrites old history. | p1/03 metadata history/diff/revert. |
| R7 | Setup audit is a paginated projection of that same metadata history across authorized config collections, not a second best-effort audit writer. Filter by config type/item, actor and bounded time range; default newest first with an immutable stable tie breaker and live keyset pagination (not a cross-request commit snapshot). Late commits may require Refresh as pinned by the security annex. A successful metadata write and its history are atomic. | W/service/SetupAuditService.java; UI/SetupAuditTrailPage; inventory decision for core.audit.setup-audit-trail. |
| R8 | History, differences, setup audit and references preserve tenant and current access restrictions. Server-only credentials and newly forbidden fields cannot leak through historical snapshots, labels or diff previews. Deleted items retain authorized history without exposing it to ordinary record readers. | Existing metadata contract and14; anticipated24 must use the same read projection. |
| R9 | Settings are discovered from setting definitions and rendered by their value schemas, groups, units, documentation and scope/exposure metadata. Show effective value and source separately from this scope's override. Removing an override reveals inherited/default value, rather than storing that inherited value. | p1/04 scope resolution; UI/MapSettingsPage and specialized settings pages. |
| R10 | Quota settings show actual usage, effective limit and source/tier. Unlimited, zero, unknown/unavailable usage and exceeded limits are distinct states. Do not invent a percentage for unlimited/unknown limits or turn an unavailable usage service into zero. Use06's APIs and permissions. | UI/GovernorLimitsPage; approved06. |
| R11 | A data dictionary lists schema/field metadata and lets the user inspect direct/transitive dependencies and dependants from08's graph. Read-only diagrams/lists use natural-key identities and show missing/deferred references; deletion impact remains server-authoritative. |08 graph and impact APIs; Phase 2 row19. |
| R12 | Generate stable setup route/category metadata for each config type. Routes are ordinary permission-filtered package rows, writable under33 and recoverable under41; each targets the one seeded view `core.config-editor` with a literal `configType`. Deep links survive reload. |09a setup bundle, Phase 2 row19, p2/41 C3 and C11; p1/11 setup routing. |
| R13 | Platform administrators can list/create/edit tenants and invoke existing lifecycle operations, with explicit confirmation for disruptive transitions and actual server status/errors. Tenant managers cannot enumerate another tenant or gain platform privileges via this page. Do not add tenant deletion or duplicate bootstrap-token/credential protocols. | UI/TenantsPage; existing p1/06 tenant management;17 owns first-admin invitations. |
| R14 | Shared forms/tables support keyboard navigation, labelled inputs and inline errors, visible focus, usable contrast and compact controls. Unsaved-change navigation is guarded; successful saves refresh shared query data. Long lists remain paginated and UI bundle loading stays within existing entry budgets. | User's full-time enterprise-work requirement;09a bundle contract. |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | Replace a separate best-effort setup_audit_trail writer with a read projection of transactional metadata history. | yes | Explicit inventory/Phase 2 decision; avoids holes and duplicate attribution. |
| C2 | Replace fixed Map/governor and per-config page schemas with generated, grouped settings and config editors. Specialized controls compose shared descriptors when needed. | yes | Runtime metadata remains the single source; improvements cascade across modules. |
| C3 | Setup blocks are loaded from the setup MFE; the shell entry does not import them. A screen is a seeded view of those blocks. | deployment |09a boundary and entry budget; p2/41. |
| C4 | Use Next JSON:API, typed SDK transport, current permission checks and optimistic concurrency; do not copy reference endpoint shapes or permissive error-or-empty tests. | yes | Existing approved contracts; stale updates and invisible failures are unacceptable. |

## 4. Not ported

| What | Why / evidence |
|---|---|
| Independent non-fatal setup audit INSERT | SetupAuditService catches failures; inventory explicitly replaces it with metadata history. |
| Fixed section option list | Reference audit UI hardcodes Collections/Fields/Profiles/OIDC/Tenants/Sharing. Next derives labels/types from the registry. |
| Hardcoded tenant slug in UI acceptance | Reference audit E2E navigates /default/audit-trail. Next tests use disposable fixture origins and metadata-driven routes. |
| Credential/bootstrap protocol duplication |19 consumes existing APIs;17 owns invitation/reset delivery. |

## 5. Approved history delegation and technical contract

The [editor security/protocol annex](19-editor-security-contract.md) now pins the generic
projection, current schema/authority, history, settings scope and generated-route contracts.
Root independently closed technical/security SPEC review at `263bef075b06e8e3ad1f7cab1d9e84ef24b87d78`;
Craig selected history option A on2026-11-04. No open A/B decision remains.
Recommendation: server-owned generic natural-key addressing over the existing write pipeline;
no parallel validation/write engine and no per-type browser translation rules. This is a
proposed boundary, not permission to implement an unreviewed API.

Concrete contract gap found during extraction:08's `config-items` list has natural-key IDs
`<type>/<key>` and content without UUIDs; it currently exposes read/graph resources, not
generic natural-key writes or an item-detail ETag. Existing writes/history address underlying
record UUIDs. Renaming a natural key must not be implemented as silently changing a JSON:API
resource ID through PATCH, nor by inventing a second validator. Review a generic record-backed
addressing/projection adapter versus a distinct mutation-resource contract, including reference
resolution, full-item versus partial-update semantics, immutable fields, omitted/null values,
rename conflicts and ETags. Preserve08's published identities unless an explicit reviewed
contract change says otherwise. The three draft UI cases intentionally do not settle this gap.

Craig approved option A on2026-11-04: nonpersonal CONFIG history requires current VIEW_SETUP
AND current Cedar collection READ under the same active, non-PORTAL principal/tenant gate,
plus current field/exposure restrictions. Apply this identically to existing history/version/
diff routes and new audit projections. Ordinary object READ alone does not authorize setup
history. No new VIEW_SETUP_HISTORY permission is introduced. Personal/deleted-history
fail-closed rules, live pagination and all runtime proof requirements remain unchanged.

## 6. Test map — runtime proof pending

Draft `acceptance/ui/tests/admin/generated-config-editors.spec.ts` adds three unrun cases:
every discovered config type has a generated deep link (R1/R2/R4/R12, C2/C3), a failed items
request is visibly an error rather than empty (R2, C4), and required-name validation followed
by a real profile create/read/reload/delete through the common pipeline (R3/R4).
The proposed UI surface is `/config/<percent-encoded-type>`, rooted at `config-editor` with
`config-list`, `config-form`, `error-message` and `empty-state` markers. Visible New/Save
controls and labelled fields use standard roles; these markers do not carry business schemas.
These contracts still require review alongside the generic mutation API design. They do not
establish arbitrary new-type registration, concurrency, permission or full accessibility proof.

Required black-box UI/API cases: dynamic type discovery/editor; schema validation and retained
draft; reference resolution and immutable fields; provenance; two-editor stale-write conflict;
history/diff/revert/new-version; cross-type audit and rollback; unauthorized/foreign historical
reads; inherited setting/override removal; quota unlimited/zero/unavailable; graph impact;
generated deep links; platform tenant lifecycle and denied tenant manager; keyboard/focus and
unsaved navigation. Each R1–R14 and C1–C4 needs an executable Next-only case or named internal
test before this becomes review-ready. No test or deployed result is claimed by this draft.

## 7. Contracts touched

Use08's config-types/items/schema/graph resources, existing metadata version/diff/revert
contracts, p1/04 settings,06 quotas and p1/06 tenants. Proposed generic item mutation and
cross-config history resources require explicit kn-protocol OpenAPI/schema review first.
Current permissions and capability metadata must be verified against actual source, including
history of deleted items and protected setting scopes. SPEC approval is recorded above;
protocol publication and production implementation/proofs remain required.

### Recommended generic editor projection — technical review required

Keep08's natural-key `config-items` resources unchanged. Recommend an additional writable
`config-records` projection with stable type-qualified `<configType>/<recordUUID>` identity, under
`/api/admin/config/types/{type}/records` and `.../records/{recordUUID}`. The path
parameter is the canonical underlying UUID, not the slash-containing JSON:API resource ID.
The SDK adapter constructs this nested path from separately validated type and UUID; it
must not percent-encode the compound ID into one route segment. Reject a body resource ID
whose type or UUID disagrees with the path before invoking any mutation. Its JSON:API attributes include
read-only configType/key/provenance/modified and one editable `content` object in08's item
form. POST/GET/PATCH/DELETE operate on that stable identity; renaming a key updates content
and derived key without changing the resource ID. This is a schema-driven projection adapter,
not a second database table or parallel business-validation engine. Final paths/shapes/error
contracts require protocol review before implementation.

The server generically resolves references according to08's actual item-form codec: top-level
physical by-id references are represented as target natural keys; nested JSON references retain
their schema-declared representation. Do not rewrite every x-kn-ref into a UUID. Reuse the
schema walker and tenant/platform target rules, then invoke the existing record write pipeline
under the original caller. All normal validators, grants, guards, history, provenance and
outbox behavior remain authoritative. No hardcoded type adapter or caller-authority promotion.
Reads require VIEW_SETUP plus applicable underlying read permissions; writes also require
underlying create/update/delete permission. Capabilities shown in the UI are hints, not tokens.

GET detail needs an explicit representation validator plus schemaHash; it cannot blindly reuse
an underlying row updatedAt tag as cache freshness across schema/permission changes. Prefer
no-store and a representation validator binding row revision, schema and current projection,
with an explicit translation to the pipeline's row precondition under the same locked write.
PATCH, DELETE and revert require If-Match; stale writes create no history/outbox version.
SchemaHash is a separate form-schema precondition, not a replacement for concurrency or
current authorization. Scope browser caches by tenant, principal/security revision, type and
record, and invalidate them on account/tenant switches and configuration invalidation.

`content` replacement covers the caller-visible editable domain only. The server locks and
rechecks current permissions/schema/preconditions before computing a generic field delta.
Omission may clear an optional EDITABLE top-level property; hidden, immutable, derived or
server-maintained values are preserved, never interpreted as requested removal. The browser
shows permitted read-only values separately and submits only editable properties. Explicit
attempts to submit forbidden values fail even when a guessed value matches storage; unchanged
immutable presentation must not manufacture a forbidden write or an equality oracle. Validate
the reconstructed complete prospective item through the existing schema/pipeline. Explicit
null inside a JSON-valued attribute stays distinct and preserved. Missing/malformed references and
rename collisions fail atomically through existing guards. Invalid forms retain their draft.
No ambiguous POST retry is advertised as idempotent; after response loss the UI reports the
uncertain outcome and refreshes before another mutation. Schema changes during editing must
be detected and presented without silently discarding or coercing input.

History/diff/revert link to the same underlying record identity. An authorized generic history
projection must preserve the current pipeline's ETag/version semantics, including new-version
creation on revert, rather than applying a historical snapshot through a direct store UPDATE.
Deleted-item history authorization and cross-type audit filtering remain explicit technical
review items. Extra endpoint code is justified only as generic addressing/projection; if
source review establishes an equally sound existing adapter, prefer reuse and revise this
proposal and its tests together. This draft does not approve either implementation.

The independent Next review found concrete additional implementation work. Current config
snapshots prove VIEW_SETUP/platform-setting filtering, not every current14 row/field check;
reuse the actual read Gate rather than call that snapshot authorization-complete. Existing
history snapshots require one current-field/server-only projection for history, diff, audit,
changedFields, labels and reference display; counts/pagination also cannot leak hidden items.
Deleted-item history needs an explicit reviewed current authorization rule before this spec
is ready, since there is no live row on which to run an owner predicate. Current diff collapses
missing top-level values into null; accurate R6 requires protocol presence indicators or
another information-preserving projection, never a UI guess. Add distinct missing/null cases
and a field becoming server-only after an older snapshot was stored.

No exported JsonSchemaForm exists in the inspected current SDK packages. Build a shared
schema-form model/control layer using existing dense UI primitives and RecordForm's error,
draft-retention and conflict behavior; current JSON textarea handling is not nested/schema-from
form support. Keep settings/quotas and tenant lifecycle on their existing authoritative APIs,
composing common components rather than forcing their semantics into config-record replacement.

Current14 admits collection READ, but the history path bypasses live-row predicates once
admitted; do not invent a deleted-row owner check by calling that existing path unchanged.
The proposed nonpersonal config-history gate above must cover every entry point and current
row/field visibility. `personalField` is currently an export classification, not a trusted
tombstone-owner policy. No installed personal config declaration was found in the review;
default-deny deleted personal-type payloads until an explicit trusted policy exists. Later
personal types must declare and test that policy before claiming full history integration.

The actual pipeline offers locked-row precondition callbacks, but currently accepts missing
or wildcard row preconditions in general CRUD. The editor projection must enforce its own
required validator and compute the editable-domain delta in a closed after-lock transform,
without bypassing Admitted/current Gate evidence or performing an unguarded pre-read.
Schema/static registry caches do not prove freshness of dynamic schema-from settings. Declare
the lock/version/admission contract for those sources and test races with source/schema edits;
SDK17 preparation exists, but completed Core17 integration and the new guard-prefix owner
cannot be assumed available. Test stale row, stale schema, current
permission change and dynamic-schema-source change separately, with no history on refusal.

## 8. Docs to update

Finish extraction from reference settings/tenant docs and historical acceptance suites;
verify current Next APIs and shared components; write the complete acceptance/test map and
technical contracts; obtain Craig's spec review before a distinct session implements it.
Update owning guides, setup route/catalog descriptors, inventory Next-test mappings and
actual merged/deployed evidence. The complete Phase 2 gate remains required for full-phase completion. Larger completed
milestones may be tagged and released after their exact-source integration gates pass,
as authorized by Craig; this draft is not evidence of such a pass.


## 9. Executable contract matrix and required internal proofs

19 draft black-box cases: the original3 browser IDs are unchanged, plus6 browser and10 API
contracts. All are Next-only and scoped p2/19, outside the CLOSED implemented milestone.
Types/discovery are tooling evidence; none was run against a deployed19 runtime.

| Rule | Executable contract location / case | Required production fault proof, pending |
|---|---|---|
| R1 | ui/generated-config-editors: every discovered type; metadata/editor-projection: editor types separate from08 identity | S01/S11 actual new registered type without page switch |
| R2 | ui/generated-config-editors: failed item request visibly error; generated-admin-workflows: keyboard form; API editor types/list | S09 SQL pagination/bounds; S12 dense table loading/error/focus |
| R3 | original generated form required-value/create; API optional editable omission; UI conflict retains losing draft | S02/S03 nested/schema-from/ref/unknown/required/null/array/no-op codec |
| R4 | original discovered read-only types; API read-only guesses denied/missing-wildcard preconditions | S03/S04 forged capabilities/current revocation/seeded ownership |
| R5 | API stable rename, stale row/schema, required validators; UI two actual editors | S04/S05/S06 locked transform/head/source races and pool1 |
| R6 | API history revert new version/old immutable facts | S07/S08 actual stored-presence diff/current mask/deleted/no resurrection |
| R7 | API committed write filtered audit/refusal adds nothing; audit rejects unbounded filters; existing two-editor browser case traverses actual audit then Refresh requests first page and replaces rows | S09 guarded two-connection late commits on BOTH cursor sides, rollback, immutable tuple/equal timestamps, filter/count/cursor authority and late-client-generation completion |
| R8 | API ordinary/foreign history denied through legacy paths | S07 historical fields/labels/counts/personal types/current exposure |
| R9 | API stored override delete reveals inheritance; UI effective source/actual allowed scopes | S10 current protected/platform/tier/other-tenant/scope checks |
| R10 | UI actual registered quota with controlled finite/zero/unlimited/exceeded/unavailable read responses | S10 actual backend usage/limit authority; UI faults are NOT backend quota proof |
| R11 | UI real graph dictionary dependency/dependant navigation | S02/S11 current graph authorization, missing/deferred edges and delete guards |
| R12 | original generated deep links and dictionary reload | S11 current manifest per-type admission; a generated route reads its literal param (p2/41) |
| R13 | UI supported tenant status confirmation cancel sends no mutation | S10/S12 actual authorized status/create/edit and denied tenant manager, existing17 receipt handling only |
| R14 | UI keyboard associated errors/unsaved Stay; conflict retains draft | S12 actual accessibility contrast/touch/focus/pagination and09a bundle build budgets |

Paths above abbreviate `acceptance/ui/tests/admin/*.spec.ts` and
`acceptance/metadata-contract/tests/editor-projection.spec.ts`. C1 maps R6/R7, C2 R1/R3/R9/R10,
C3 R12/R14 and C4 R4/R5/R8/R13. Named internal S01–S12 in the annex must run the ACTUAL Core
codec/SQL/pipeline and SDK/Shell components, not a parallel model. No row is marked passing.

Selected19 fixtures must supply MEMBER_TOKEN, EDITOR_READ_ONLY_TOKEN with current VIEW_SETUP
and full profiles READ but no UPDATE (proves readable-only fields remain visible), approved
history-entitled EDITOR_HISTORY_TOKEN,
EDITOR_FOREIGN_PROFILE_ID plus its authenticated EDITOR_FOREIGN_API_BASE_URL/TOKEN on
a different tenant path of the same trusted Edge origin (prove it exists first), a registered disposable
EDITOR_SETTING_KEY/VALUE_JSON with no tenant override, and EDITOR_LIFECYCLE_TENANT_ID. Missing
fixtures fail selected cases, never skip. The history-entitled token avoids silently choosing
a new entitlement in tests; gate provisioning uses approved current VIEW_SETUP + READ. Quota response interception
modifies only reads of a real registered quota for component-state proof; no fake backend store
or fake authorization implementation counts as security evidence.

Protocol must publish the NEW closed routes/shapes/headers/errors, source-closure/schemaHash,
projection validator, presence union and bounded audit queries from the annex before code.
Current underlying settings, quotas and platform tenant APIs retain their own authority and
scope semantics; generated UI does not add a new credential or tenant-deletion command.


### Audit pagination source correction

`record_version.created_at DEFAULT now()` is transaction-start time; existing history INSERT
omits created_at. A frozen upper timestamp cannot exclude all later commits. R7 therefore uses
live descending `(created_at,historyUUID)` keyset pagination, with current authorization each
page and explicit Refresh for late commits above the cursor. No UUID/sequence commit-clock
claim or retained cross-request transaction. S09 requires actual paused production SQL writer
races below and above the cursor, same-timestamp ties, revocation/reload and rollback. Static
black-box pagination proves ordering/no duplicates only, not that concurrency injection.

## 9a. Built ahead by slice 35 (2026-11-07)

Slice 35's R5 and R17 needed two parts of this slice, built to this spec's shape; the implementer
keeps them and does not rebuild them:

- `JsonSchemaForm` in `@kn/blocks` (kn-sdk-web #51): a form from a JSON Schema and the `x-kn`
  vocabulary, with errors by JSON pointer and `renderField` for custom controls. Its descriptor
  `kn.json-schema-form` has no placement: code only. The server stays the validator.
- The history panel (`mfe/setup/src/blocks/builder/History.tsx`, kn-shell #53): versions newest
  first, `_diff` against the current version, `_revert` under `If-Match`. It lives in the builder
  and reads `ui-views`. Slice 19 lifts it to a shared block and passes the collection and the id.

Nothing else of this slice is built.
## 10. Build record (2026-11-07)

Built by an implementer session distinct from the extractor. Craig authorized the night's work
("continue and finish phase 2 without me … auto approve everything including security", 2026-11-06),
so the design calls below were made and merged without his review; each is open to reversal.

### Design calls

| # | Call | Why |
|---|---|---|
| D1 | Config edits use the **generic record API** (`/api/{type}`, `_history`, `_diff`, `_revert`), not a new `config-records` projection. | It already has the Gate (Cedar), p2/24 FLS, the pipeline's validators, `If-Match`/ETag, atomic history and provenance: §5 allows reuse when source review finds an equally sound adapter, and a second write path would duplicate all of it. The published `config-records` contract (kn-protocol #85) was never implemented and is withdrawn (kn-protocol #141). |
| D2 | One parameterized route family targets the one view `core.config-editor`: `core.config` `/config/:collection`, `core.config.new` (`{mode: "new"}`), `core.config.record` `/config/:collection/:id`. | R12's "one seeded view, literal `configType`" holds with the type bound from the path; the parameter is `collection` because the record blocks navigate with `{collection, id}`. A new type needs no route row; the data dictionary links each type to its editor. Per-type setup-hub entries are not generated (§10 → Closed 2026-12-06). |
| D3 | Option A is enforced in the record API: a config type's four history routes need a non-PORTAL caller with `VIEW_SETUP` besides the type's READ (`RecordGate::setup_history`), detail "Reading the config needs the VIEW_SETUP permission". | Annex §5, identically on existing and new history reads. |
| D4 | The setup audit is `GET /api/admin/config/audit` (kn-protocol `openapi/core/config-audit.yaml`): a live keyset over `record_version` by (`created_at DESC`, `id DESC`); position in `filter[before]` (older) or `filter[after]` (newer; both at once is `400`), opaque, bound by a SHA-256 to the filters and resolved range, since kn-jsonapi admits only `page[number]`/`page[size]` and `page[number]` here is `400`. The list carries `self`, `first`, `last`, `prev` and `next` (p2/40 rule 10), and every entry `links.self` to `GET /api/admin/config/audit/{id}` (`getConfigAuditEntry`, the same authorization; an unknown, foreign or unreadable id is `404`). | R7, the pagination correction above, p2/40 rule 4. A tampered or moved position is `400`. |
| D5 | The audit serves only types the caller may READ for every row (Cedar `is_all`), excludes personal types (`ui-menus`), filters `changedFields` by current FLS, and answers `Cache-Control: private, no-store`. Range bounds are settings `history.audit.default-range-seconds` (86400) and `history.audit.max-range-seconds` (2678400). | R8; rule 1 (bounds are data). |
| D6 | `record_version` is append-only: a trigger refuses `UPDATE` (kn-core migration `0035`), plus the keyset index. | C1: history is the audit; it must not be rewritten. |
| D7 | The tenant screen offers the closed status enum and leaves allowed moves to the server (`409 INVALID_STATUS_TRANSITION` shows as an error); a move away from `ACTIVE` is confirmed. No delete. | R13; the server owns lifecycle rules. |
| D8 | Settings and quotas write this tenant's override through `/api/admin/setting-values`; the setting value form is `JsonSchemaForm` over the definition's schema; quota states are `unlimited`, `unknown`, `at`, `over`, `within`, with a percentage only when both numbers are known and the limit is positive. | R9, R10. |

### Where it is

- kn-protocol #127, #128 (audit contract, `filter[before]`), #129 (catalog, settings).
- kn-core: `core_authz::config_audit`, `RecordGate::setup_history`, `core_metadata::history::audit`,
  migration `0035_setup_audit.sql`, the seeded views/routes; tests
  `authz_it::setup_audit` (audit projection, keyset, tampering, bad filters, 403s, tenant
  isolation, append-only).
- kn-shell #58, #60, #64 (the settings read): `kn.config-editor`, `kn.config-audit`, `kn.config-dictionary`, `kn.settings`,
  `kn.quotas`, `kn.tenants` in `mfe/setup/src/blocks/config/`; pure rules in `model.test.ts`.
- kn-dev acceptance: `ui/tests/admin/generated-config-editors.spec.ts` (3),
  `ui/tests/admin/generated-admin-workflows.spec.ts` (6),
  `metadata-contract/tests/config-history.spec.ts` (5, replacing the `config-records`
  draft `editor-projection.spec.ts`). All 14 passed on a local all-in-one test stack on
  2026-11-07 (kn-core #141's seed, kn-shell `519fb97`), the UI cases twice in a row; no gate
  run is implied.

### Closed 2026-12-06

Each row below was open in the 2026-11-07 record. The status was checked against main at
`1b8517f70`. Each row is now built and tested, or re-scoped because another mechanism already
does its job.

- **The `config-records` projection, `form-context`, `reference-options`, `schemaHash` /
  `If-KN-Schema-Match` and the lock-prefix foundation (annex S05/S06): re-scoped, replaced by
  D1.** These were the parts of a second write path that D1 chose not to build. The generic
  record API already does each job:
  - *Writes and locks*: `config-records` and the lock prefix. Every config write goes through
    `core_metadata::Pipeline`, which runs the Gate, p2/24 FLS, the validators and `If-Match`, and
    locks and versions the row in the write's own transaction. History is written in that same
    transaction (D6). No transform runs between a lock taken elsewhere and the write, so S05/S06's
    lock-prefix seam has nothing to guard.
  - *Form context*: the form gets its fields from `GET /api/collection-definitions/{type}`, the
    same p2/10 schema the record blocks use for every collection, with current FLS applied. A
    `schemaFrom` field gets its own editor. Setting values use `kn.settings`' `JsonSchemaForm`
    over the definition's schema (D8). Credentials use `kn.credential-editor` (p3/05). For
    `scheduled-jobs.parameters`, the server validates against the job type's current schema.
  - *Reference options*: a reference field is `RecordForm`'s combobox over the target
    collection's record API, read under the caller's current READ. No option list is built apart
    from what the caller may read.
  - *Stale schemas*: a client holding a stale schema cannot write past the server.
    `core_api::records` checks the definition version on every write and validates the body
    against the current definition, so `If-KN-Schema-Match` would only repeat that check. The
    `config.editor.*` settings of the security contract were never registered.
- **S07 (deleted items, no resurrection): built.** `authz_it::setup_audit::deleted_config_history_stays_readable_and_never_resurrects`
  checks the following:
  - A deleted config item's `_history` still lists DELETED, UPDATED and CREATED, newest first.
    `_history/{n}` and `_diff` between stored versions still answer.
  - A diff to `current` is `404`, and `_revert` is `404` and writes nothing.
  - The audit's newest entry is the DELETED one.
  - A Standard User member gets `403`. Another tenant gets `404` and sees no entries.
- **S09 (two-connection late commits, both cursor sides): built.** The tests hold a real
  production writer: a second admin connection takes the row's `FOR UPDATE` lock, and
  `pg_stat_activity` shows the API write waiting on it. A row's `created_at` is its
  transaction's start.
  - *Below the cursor*: `audit_late_commit_below_cursor_joins_live_page`. A write that started
    before a page was read, but committed after it, appears once in the continuation, because the
    keyset is live.
    - The late writer is a picklist update. Picklists feed the authorization compiler, so the
      update holds the tenant's exclusive metadata fence while it waits on the row lock.
    - The newer entry is therefore a flow, which takes no fence; a second picklist write would
      wait behind the first.
    - The audit is read across types from a `filter[since]` taken from the database clock.
    - Config writes to fenced types are serialized per tenant, so among those types alone this
      race cannot happen.
  - *Above the cursor*: `audit_late_commit_above_cursor_requires_refresh`. The setup is twin items
    with equal timestamps from one config apply. A late write above the cursor is absent from the
    continuation; the rest is exactly the first traversal minus its first page. Refresh
    (`links.first`) shows the late write first.
  - *Revocation*: the same test moves the reader to Standard User mid-traversal, and the next
    page is `403`. The cursor carries no authority.
- **The > 1 MiB proofs: built.**
  - `config_item_over_one_mib_round_trips`: a 1.5 MiB description goes through create, `PATCH`,
    `GET`, `_history/1`, `_diff` and the audit intact.
  - `a_lower_body_limit_refuses_a_large_item_and_loses_nothing`: with `edge.request.max-body-bytes`
    lowered to 1 MiB, the same create and update are `413 PAYLOAD_TOO_LARGE`, and the stored item
    and its history are unchanged. The bound is that setting (default 10 MiB); no editor setting
    of its own was registered.
- **R14's unsaved-change guard: built.**
  - *`RecordForm`*: `@kn/blocks`' `RecordForm` gained the code-only `onDirtyChange`. It reports
    `true`/`false` as the form's dirty state changes, `false` before a successful save moves on,
    and `false` on unmount.
  - *`kn.config-editor`*: mounts a `useBlocker` guard while the form is dirty. Leaving for another
    path opens an alert dialog (`core.config.unsavedTitle`, Stay / Leave). Closing or reloading
    the tab asks the browser's question. A save, or a change of query alone, never asks.
  - *Tests*: kn-shell `ConfigEditor.test.tsx › asks before leaving unsaved input, stays on Stay and
    leaves on Leave` and `› leaves without asking once the input is saved`.
  - *Title marker*: the view builder's `*` in the tab title is not copied here. The shell sets the
    document title per page, so the marker could not be kept reliably.
- **Generated per-type setup-hub entries (R12's category metadata): re-scoped.** D2 serves every
  config type through one route family. The setup hub's entries are `ui-routes` rows with a
  `setupCategory` (p2/41 C6):
  - `core.config-dictionary` (category `dataModel`) lists every type the caller may read and links
    each one to `core.config`.
  - The types admins use daily already have curated rows: profiles, OIDC providers, sign-in
    methods, credentials, scheduled jobs and the others in `core-model`'s `hub-entries.golden`.
  - Generating one row per type would repeat those rows and the dictionary. A tenant that wants a
    type on the hub adds an ordinary `ui-routes` row (p2/33), which needs no code.
- **Deployed proof on both topologies and the Phase 2 gate: done.** Phase 2's gate has passed.

### Open (not built, or not proven)

- Diff presence (R6): the existing diff collapses "absent" into `null`; accepted risk.
- Personal-type history (`ui-menus`) keeps the p2/41 R20 behavior; the audit leaves it out.
- A draft on an authorization type (`profiles`, `profile-*-permissions`) does not survive a
  peer's save: the write changes authorization, and the view gate closes every open view on that
  (spec p2/29 annex §5), so the editor remounts before its own save could meet the `409`. R5's
  browser case therefore edits `global-picklists`. Keeping such a draft needs the setup drafts
  store to hold block-internal form state; not built.
- `Cache-Control`: kn-protocol `config-audit.yaml` states core's `private, no-store`, like its
  sibling contracts; through the edge's API header profile a client sees `no-store`, which is
  what the acceptance case checks. Aligning the contracts with the edge is one protocol change
  for every such file, not this slice's.
- R13's platform-admin confirm flow in the browser: the UI suite's fixture admin is not a
  platform admin, so the browser case proves the refusal; the status move and its confirm
  dialog are covered by `model.test.ts` and core's own tests only.
