# P2.15 — Picklists

> **Status:** 🟡 Implementation merged — Core #69, Rust SDK #36, SDK-Web #27/#28, shell #27/#28 and protocol #60/#62. Core final PR CI: 660 passed, one existing skip; image/wiring passed. Exact-source integration, nine deployed slice cases and full Phase 2 gate remain pending. No new tags/releases.
> **Repos:** kn-core, kn-protocol, kn-sdk-web · **Extractor session:** Phase 2 orchestration, 2026-11-02 · **Implementer session:** separate session required
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505` — code at this SHA takes precedence.

## 1. Scope

Inventory rows: `core.metadata.picklists`; the PICKLIST and MULTI_PICKLIST portion of
`core.metadata.extended-field-types`. Depends on p2/05, uses built p2/08 schemas/graph and
p2/10 generic SDK. Field-owned options, shared global options, dependencies, validation,
operators and generic controls. Record-type subsets belong to p2/24, layouts to p2/28.
This draft and its tests are extraction, not implementation or deployed-pass evidence.

Reference prefixes: RC = `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime`;
W = `kelta-worker/src/main/java/io/kelta/worker`; UI = `kelta-ui/app/src`;
DOC = `kelta-marketing/src/content/docs/data-model/picklists-and-record-types.md`.

### Configuration contract

Existing `fields` gains a JSON attribute `picklist`:

```json
{"values":[{"value":"open","label":"Open","active":true},{"value":"closed","label":"Closed","color":"#808080","active":true}],"restricted":true}
```

Or `{"global":"ticket_status"}`. Exactly one of `values` or `global`; no local overrides on
a global reference. Global resolves a tenant natural key, not a UUID. Option array order is
display order. `value` is a nonempty string of at most 255 Unicode scalar values; `label`
defaults to value and has 1–255 scalar values; `active` defaults true; optional color matches
`^#[0-9a-fA-F]{6}$`. Duplicate machine values use exact case-sensitive equality without trim
or normalization. Empty option arrays are valid. Unknown config/option members fail.
`restricted` defaults true. Labels and colors never enter record storage.

`global-picklists` is a tenant-owned config type with natural key `name`, attributes `name`,
`displayName`, optional `description`, `values`, `restricted`; same options schema. Name uses
existing collection-name grammar; displayName defaults to name. Generic JSON:API CRUD,
provenance, history, outbox and ConfigChanged apply. Read requires VIEW_SETUP, write
CUSTOMIZE_APPLICATION. Authorized record users obtain option metadata through existing
collection schema/field-read paths; setup-list permission is not required to render a field.

Use existing field `default`: scalar for PICKLIST, array for MULTI_PICKLIST, active and valid
against its source. Defaults apply only when omitted on create; explicit null stays null.
Required rejects null/empty string for scalar, null/[] for multi. Optional accepts null and
multi []; empty string is never a selectable option. Nonstring items never coerce.

Dependent field adds `picklist.dependency` alongside its source:
`{"field":"region","mapping":{"EU":["DE","FR"],"NA":["US","CA"]}}`.
Controller must be an active PICKLIST in the same collection, never self or multi-valued;
dependent may be scalar or multi. Mapping keys/items must exist in their sources, including
inactive values for historical mappings. Duplicate mapping items fail. Missing/null controller
or absent mapping key permits no nonempty dependent choice. Empty optional dependent remains
valid. Chains allowed, cycles fail. Mapping remains a whitelist with unrestricted sources.
Removing values referenced by a mapping fails; deactivate instead. Config writes validate
atomically with 400 VALIDATION_FAILED and a pointer to the owning config attribute.

### Storage and query contract

Seed `PICKLIST`: string; `MULTI_PICKLIST`: string with storageConfig.many true. Aliases and
renderer keys are `picklist` and `multi_picklist`; search exact. Native array, no JSON or
semicolon serialization. Multi preserves input order and rejects duplicate items with 400
picklist. Scalar inherits string operators. A scalar sorts by its option's
position, then values outside the options, then null ([p8/36](../p8/36-workbench.md) R41; it was the machine value's order).

Multi supports isnull; contains (one exact element); containsAny/containsAll (JSON string-array
query operand); eq/neq (ordered array equality, JSON string-array operand). containsAll=[]
matches all non-null arrays, containsAny=[] none. Null matches none, including neq. Duplicate
operands have no extra meaning. Invalid operand, text/order operator or multi sort returns
400 INVALID_QUERY with source.parameter. Publish operators/operand shapes in generated
metadata so controls and SDK do not maintain a second matrix.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | Field options or shared global options resolve to machine strings; label changes never rewrite records. | DOC “Field picklists vs global picklists”; UI/hooks/usePicklistOptions.ts |
| R2 | Restricted sources reject unknown values; unrestricted accept nonempty free strings without inserting options. Nonstring scalar/items return 400 type; invalid membership/duplicate values return 400 picklist at /data/attributes/field, no mutation. | DOC “Values”; RC/validation/DefaultValidationEngine.java:147-154,336-357 |
| R3 | Retired options remain readable and can be retained unchanged. Newly selecting an inactive option fails. Multi update may retain existing inactive items but not add them. Unrelated PATCH succeeds. | DOC “Deactivate, never delete” |
| R4 | Labels, colors, active state and order round-trip; controls offer active options in order, display inactive historical labels, and show unknown unrestricted strings verbatim. | DOC “Values”; UI/hooks/usePicklistOptions.ts |
| R5 | Dependencies use final merged record on PATCH. Controller-only changes that invalidate dependent values fail atomically with 400 picklist_dependency at dependent pointer. Clearing optional dependent in same PATCH succeeds. | DOC “Dependent picklists” (server enforcement added C3) |
| R6 | Global names unique per tenant; same name in another tenant is independent; foreign keys/IDs never resolve; generic permissions apply. | W/service/PicklistValueCreationService.java:45-78; W/repository/PicklistValueRepository.java |
| R7 | Valid defaults apply on omitted create only. Invalid defaults/config fail with 400 VALIDATION_FAILED at the config attribute. | DOC “Values”; existing p1/08 defaults |
| R8 | Referenced global list deletion is restricted; unreferenced list deletes atomically with embedded options. Option removal never rewrites historical records. | W/service/GlobalPicklistDeletionService.java:52-69; DOC retirement guidance |
| R9 | Config mutation uses transactional outbox and ConfigChanged-only registry mutation; same-pod read-after-write is immediate and every replica converges. | W/listener/PicklistValueRefreshHook.java; guide rule 3 |

Retirement exemption applies only to exact values already present on this record, not another
record's historical values. Recheck dependency pairs only when controller/dependent changes;
unrelated PATCH need not repair old invalid pairs. Replacement validates every submitted pair.
Config edits do not scan/rewrite records. One write uses one consistent registry snapshot;
concurrent config updates affect later writes, never half a write.

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | Embedded option arrays and dependency mapping replace picklist-values/picklist-dependencies endpoints and polymorphic source IDs; global references participate in p2/08 graph, restrict delete. | yes | Atomic config items, no orphan cleanup service. |
| C2 | Native many-string storage, duplicate rejection and explicit element/equality operators as above. | yes | Typed arrays and predictable element matching instead of serialized text. |
| C3 | Server enforces dependencies, including final merged PATCH, rather than only client filtering. | yes | Every API client obeys business constraints. |
| C4 | Field default replaces option default flags; array order replaces sortOrder/sorted. Generic JSON:API errors; duplicate name 409 UNIQUE_VIOLATION; missing reference uses p2/08 reference errors; referenced delete is 409 IN_USE. | yes | Reuse existing defaults, schema and graph. |
| C5 | Newly selecting inactive values is forbidden; unchanged historical values remain. Removing options does not rewrite records. | yes | Safe retirement without losing history. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| GLOBAL/FIELD discriminator, source UUIDs and independent value/dependency endpoints | Replaced C1, same user jobs | DOC; W/service/GlobalPicklistDeletionService.java |
| Client-only dependency checking | Reference gap fixed C3 | DOC describes console/app filtering |
| Record-type subsets | Separate p2/24, not cut | specs/p2/README.md; DOC record types |

## 5. Open questions

Craig approved the contracts below on 2026-11-02: retain inactive historical selections,
block new ones, and reject controller-only PATCH that invalidates dependent choices instead of
silently clearing business data. These are product recommendations, not a request to preserve
Java shapes. If changed, update tests before handoff to a separate implementer session.

## 6. Test map

`acceptance/api/tests/picklists.spec.ts`, all tagged forSlice('p2/15'):

| Rule/change | Test / required implementation check | Where |
|---|---|---|
| R1, R4, C1 | local metadata and stable machine values; shared global label update | black-box |
| R2, C2 | restricted scalar/multi validation; native array membership | black-box |
| R3, C5 | retirement preserves history and rejects new selection | black-box |
| R5, C3 | controller-only PATCH is atomic | black-box |
| R6 | tenant isolation and setup write permission | black-box |
| R7, C4 | defaults and malformed configuration | black-box |
| R8, C1 | referenced global cannot be deleted | black-box |
| R9 | shared global label update; transactional rollback/outbox and ConfigChanged-only mutation | black-box; kn-core internal tests during implementation |
| C2 | malformed operands, empty-array/null/operator matrix | black-box membership; kn-core query unit tests during implementation |
| C4 | generated config schemas and graph edges | metadata-contract generic items/schema suite |
| R5 | cycles, cross-collection controllers, invalid mappings | kn-core metadata validation unit tests during implementation |

The four `acceptance/ui/tests/admin/picklist-fields.spec.ts` cases additionally drive the
actual field editor, scalar/multi controls, labels/colors/active ordering, inactive historical
values, unrestricted input, dependencies, and global label refresh. They use explicit ordinary
P2/14 object grants for their owned collections. Typecheck/discovery is local evidence only;
both-topology browser acceptance remains unrun.

## 7. Contracts touched

kn-protocol adds schemas/metadata/picklist-options.v1.schema.json, fields.picklist and global
config schemas, catalog entries and OpenAPI filter operand descriptions before implementation.
fields.picklist.global references global-picklists by tenant natural key, restrict.
Controller reference extends x-kn-ref.within with {"attribute":"collectionId"}: resolve that
reference attribute on the owning field item to its collection natural key, then look up the
controller by the composed fields key in that collection (never parse composed keys). Only
by:key, scope:tenant is allowed; package validation requires the named attribute to reference
the first natural-key part of the target type. The existing within:self semantics stay intact.
Schema generation, write validation and graph traversal use this same rule. No new event topic; existing ConfigChanged and
record events carry changes. p2/10 generic SDK consumes generated schemas; @kn/blocks controls
consume options/dependencies and submit strings/arrays. No AdminClient endpoint list.

## 8. Docs to update

Implementer updates kn-core metadata/query docs, kn-protocol schemas/OpenAPI, SDK control docs,
this status, suite README and inventory completion only after real deployed verification.
No tags/releases until Phase 2 complete. Craig approved this spec on 2026-11-02; implementation remains a separate session.
