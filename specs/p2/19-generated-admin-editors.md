# P2.19 — Generated administration editors

> **Status:** Draft extraction in progress. Not approved or implemented; acceptance cases and technical contract review remain.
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
setup navigation per config type and platform-admin tenant management. All setup pages live
in `kn-shell/mfe/setup/`; shared controls live in the SDK rather than copied per page.
Depends on08,09,09a, existing settings/quotas and tenant APIs. It does not implement menu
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
| R6 | Per-item history shows actor, committed timestamp, operation and versions newest first. A version comparison displays additions/removals/changes accurately, including explicit null versus omitted values and arrays. Revert creates a new version through the normal pipeline and never rewrites old history. | p1/03 metadata history/diff/revert. |
| R7 | Setup audit is a paginated projection of that same metadata history across authorized config collections, not a second best-effort audit writer. Filter by config type/item, actor and bounded time range; default newest first with a stable tie breaker. A successful metadata write and its history are atomic. | W/service/SetupAuditService.java; UI/SetupAuditTrailPage; inventory decision for core.audit.setup-audit-trail. |
| R8 | History, differences, setup audit and references preserve tenant and current access restrictions. Server-only credentials and newly forbidden fields cannot leak through historical snapshots, labels or diff previews. Deleted items retain authorized history without exposing it to ordinary record readers. | Existing metadata contract and14; anticipated24 must use the same read projection. |
| R9 | Settings are discovered from setting definitions and rendered by their value schemas, groups, units, documentation and scope/exposure metadata. Show effective value and source separately from this scope's override. Removing an override reveals inherited/default value, rather than storing that inherited value. | p1/04 scope resolution; UI/MapSettingsPage and specialized settings pages. |
| R10 | Quota settings show actual usage, effective limit and source/tier. Unlimited, zero, unknown/unavailable usage and exceeded limits are distinct states. Do not invent a percentage for unlimited/unknown limits or turn an unavailable usage service into zero. Use06's APIs and permissions. | UI/GovernorLimitsPage; approved06. |
| R11 | A data dictionary lists schema/field metadata and lets the user inspect direct/transitive dependencies and dependants from08's graph. Read-only diagrams/lists use natural-key identities and show missing/deferred references; deletion impact remains server-authoritative. |08 graph and impact APIs; Phase 2 row19. |
| R12 | Generate stable setup route/category metadata for each config type. Keep system-owned setup routes immutable and permission-filtered; registering the routes does not lift33's general route-write restriction. Deep links survive reload. |09a setup bundle and Phase 2 row19; p1/11 setup routing. |
| R13 | Platform administrators can list/create/edit tenants and invoke existing lifecycle operations, with explicit confirmation for disruptive transitions and actual server status/errors. Tenant managers cannot enumerate another tenant or gain platform privileges via this page. Do not add tenant deletion or duplicate bootstrap-token/credential protocols. | UI/TenantsPage; existing p1/06 tenant management;17 owns first-admin invitations. |
| R14 | Shared forms/tables support keyboard navigation, labelled inputs and inline errors, visible focus, usable contrast and compact controls. Unsaved-change navigation is guarded; successful saves refresh shared query data. Long lists remain paginated and UI bundle loading stays within existing entry budgets. | User's full-time enterprise-work requirement;09a bundle contract. |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | Replace a separate best-effort setup_audit_trail writer with a read projection of transactional metadata history. | yes | Explicit inventory/Phase 2 decision; avoids holes and duplicate attribution. |
| C2 | Replace fixed Map/governor and per-config page schemas with generated, grouped settings and config editors. Specialized controls compose shared descriptors when needed. | yes | Runtime metadata remains the single source; improvements cascade across modules. |
| C3 | Setup code is loaded from the setup MFE; the shell entry does not import administrator pages. | deployment |09a boundary and entry budget. |
| C4 | Use Next JSON:API, typed SDK transport, current permission checks and optimistic concurrency; do not copy reference endpoint shapes or permissive error-or-empty tests. | yes | Existing approved contracts; stale updates and invisible failures are unacceptable. |

## 4. Not ported

| What | Why / evidence |
|---|---|
| Independent non-fatal setup audit INSERT | SetupAuditService catches failures; inventory explicitly replaces it with metadata history. |
| Fixed section option list | Reference audit UI hardcodes Collections/Fields/Profiles/OIDC/Tenants/Sharing. Next derives labels/types from the registry. |
| Hardcoded tenant slug in UI acceptance | Reference audit E2E navigates /default/audit-trail. Next tests use disposable fixture origins and metadata-driven routes. |
| Credential/bootstrap protocol duplication |19 consumes existing APIs;17 owns invitation/reset delivery. |

## 5. Open questions

No product decision is ready for review yet. Technical extraction must first settle generic
item-form mutation/addressing versus existing UUID record transport, exact history projection
permissions/filter contract, route descriptor generation and settings scope capabilities.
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

One concrete delegation choice emerged from the independent history review. Recommendation:
for nonpersonal config history, require current VIEW_SETUP and current Cedar collection READ
under the same active, non-PORTAL principal and tenant gate, plus current field/exposure
projection. That permits an already-authorized setup reader to inspect changes while refusing
ordinary record readers. Apply it to existing history/version/diff paths as well as new audit
projections. Alternative: add an explicit VIEW_SETUP_HISTORY permission for a narrower,
separately delegated auditor. Craig's choice belongs in the final review once the technical
contract and executable matrix are ready; it has not been approved here.

## 6. Test map — to complete before spec review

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
history of deleted items and protected setting scopes. No changes are approved here yet.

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
the unimplemented17 fence cannot be assumed available. Test stale row, stale schema, current
permission change and dynamic-schema-source change separately, with no history on refusal.

## 8. Docs to update

Finish extraction from reference settings/tenant docs and historical acceptance suites;
verify current Next APIs and shared components; write the complete acceptance/test map and
technical contracts; obtain Craig's spec review before a distinct session implements it.
Update owning guides, setup route/catalog descriptors, inventory Next-test mappings and
actual merged/deployed evidence. The complete Phase 2 gate remains required for full-phase completion. Larger completed
milestones may be tagged and released after their exact-source integration gates pass,
as authorized by Craig; this draft is not evidence of such a pass.


## 9. Acceptance ownership and refusal matrix

This matrix names required tests; except for the three draft browser cases above, these
are planned cases, not executed tests. Implementation approval requires filling every row
with an executable test location and confirming the protocol contracts in section 7.

| Planned test | Boundary / assertions | Rules |
|---|---|---|
| `config_projection_identity` (Core + protocol) | Rename retains UUID and compound resource ID; wrong type/UUID body is refused; encoded-slash route is never needed; natural-key read resources remain unchanged. | R1, R5, C4 |
| `config_projection_references` (Core) | Top-level by-id and nested JSON references round-trip their distinct item-form representations; foreign-tenant, missing and ambiguous targets refuse atomically. | R3–R5 |
| `config_projection_editable_domain` (Core) | Omitted optional editable values clear; hidden/immutable/derived values survive omission; explicit forbidden values fail even if equal; JSON null remains null. | R3–R5, R8 |
| `config_projection_preconditions` (Core, controlled races) | Missing/wildcard validator, stale row, stale schema, revoked permission and changed schema-from source each refuse without history or outbox writes. Race the change after the initial read, before the locked transform. | R4, R5 |
| `generated_editor_conflict_draft` (browser) | Two tabs edit one item; first commits, second reports conflict and retains its draft; reload shows committed value and does not silently resubmit. | R3, R5, R14 |
| `config_history_presence_projection` (Core + protocol) | Missing→null, null→missing and array edits remain distinct; a field newly marked server-only disappears from history, diff, changedFields, labels and references. | R6, R8 |
| `config_revert_new_version` (API + browser) | Revert uses a current validator and creates a new version; stale revert changes nothing; history versions remain immutable. | R5, R6 |
| `setup_audit_authority` (Core + API) | Cross-type pagination/filtering has a stable tie breaker; rollback creates no audit entry; tenant, principal and current read projection filter payloads and counts; unauthorized/deleted-personal payloads fail closed. | R7, R8, C1 |
| `generated_settings_inheritance` (browser + API) | Effective source and override are separate; remove reveals inheritance; scope restrictions and schema validation remain authoritative; failed save retains draft. | R9, C2 |
| `generated_quota_states` (browser) | Finite, zero, unlimited, exceeded and unavailable usage have distinct accessible text; unavailable is not rendered as zero and unlimited has no fabricated percentage. | R10 |
| `generated_dictionary_navigation` (browser + API) | Direct/transitive dependencies, missing/deferred references and server refusal of unsafe deletion; generated deep links reload; new registry fixture type needs no page switch. | R1, R11, R12, C2, C3 |
| `generated_tenant_lifecycle` (browser + API) | Platform admin sees real lifecycle results and confirmation; tenant manager cannot list foreign tenants or escalate; no new credential protocol. | R13, C4 |
| `generated_editor_keyboard_and_bundle` (browser + build) | Keyboard labels/focus/error association, guarded unsaved navigation, pagination and query invalidation; setup remains outside shell entry and existing bundle budgets hold. | R2, R14, C3 |

### Protocol review checklist

Before implementation, kn-protocol must define the config-record resource, nested UUID
routes, capability fields, required validator/schema preconditions, presence-preserving
diff shape, bounded audit filters and stable pagination. Error responses use the existing
JSON:API error envelope and include field paths where applicable; review exact existing
status/code conventions rather than introducing an independent error taxonomy here.

The dynamic-schema race must have an explicit server freshness mechanism: enumerate every
schema-from source revision in the form representation and revalidate those revisions in
the same protected write boundary, or document an equivalent transactional mechanism.
If the existing write boundary cannot atomically bind those sources, implementation must
resolve that gap before allowing the write; an unchecked pre-read is insufficient.

History delegation remains the product question in section 5. No acceptance case may
silently choose that policy. Route descriptor generation and setting-scope capabilities
also require technical sign-off against current Next source. These are remaining review
items, not reasons to claim that this slice is approved or implemented.
