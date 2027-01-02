# Errors

The error envelope of the record routes and the codes they answer (spec p1/08 R31–R35,
C23, C26; spec p2/40). Code: `crates/core-api/src/error.rs` (`ApiError`, `Context`, the `WORDING`
table); the document is rendered by kn-jsonapi (`errors`, one renderer for core, kn-identity and
the edge).

## The envelope

```json
{
  "errors": [
    {
      "status": "409",
      "code": "STALE_WRITE",
      "title": "Conflict",
      "detail": "This record was modified since you opened it. Reload the latest version and try again.",
      "source": {"pointer": "/data/attributes/name"},
      "meta": {"requestId": "…"}
    }
  ],
  "jsonapi": {"version": "1.1"}
}
```

- `status` is the HTTP status as a string; `title` is its reason phrase.
- `source.pointer` names a body member: `/data/attributes/<f>`, or `/data/relationships/<f>`
  when the body sent `f` as a relationship (spec p1/07 C22). A query error has
  `source.parameter` only (the parameter's name) and the field in `meta.field` (spec p2/40
  C15): a pointer names the request document, and a `GET` has none.
- `meta.requestId` is the request id (`X-Request-Id`, also a response header, C4).
- `meta.path` is the path without the tenant prefix, on errors without a `source`.
- `meta` may carry a code's own keys (`counts` of `CASCADE_TOO_LARGE`).
- Every `503` carries `Retry-After` from `api.retry-after-seconds`.
- A `500` never names its cause (R34); the cause is logged.

## Codes

| Status | Code | Detail | When |
|---|---|---|---|
| 400 | `INVALID_PAYLOAD` | `Request body is missing or could not be parsed as JSON`; `Request body must be a JSON:API document with a data object` (pointer `/data`); a missing `data.id` on `PATCH` (pointer `/data/id`); `'<f>' is a relationship` (pointer `/data/attributes/<f>`); a linkage that is not `{type, id}` of the field's target or `null` (pointer `/data/relationships/<f>/data`); `Request body must be a metadata-reverts document with a version number from 1` (`_revert`, pointer `/data/attributes/version`) | R20, spec p2/40 R10, R11, D6 |
| 400 | `INVALID_QUERY` | the grammar's messages (`Filter field does not exist …`, `unknown filter operator …`, …); kn-jsonapi's admission (`Unknown query parameter '<name>'`, `Query parameter '<name>' is not supported by this endpoint`, `… is given more than once`) | R12–R18, C33, spec p2/40 D4 |
| 400 | `INVALID_QUERY` | `include`: `Unknown relationship '<name>' on '<collection>' in include path '<path>'`, `Empty relationship name in include path …`, `Include path '<path>' is deeper than <n>`, `include names more than <n> paths`, `fields[<type>] names a type that is not in the document`; `_aggregate`: `Field '<f>' does not exist in collection '<c>'`, `<param> does not apply to field '<f>' of type <T>`, `<param> needs at least one field name`, `groupBy names more than <n> fields` (`source.parameter` the parameter) | spec p2/03 |
| 400 | `INCLUDE_TOO_LARGE` | `include would return more than <n> resources; request fewer records or follow the relationship's related link` (`source.parameter` `include`) | spec p2/03 C7 |
| 400 | `AGGREGATE_TOO_LARGE` | `groupBy would return more than <n> groups; narrow the filter` (`source.parameter` `groupBy`) | spec p2/03 C15 |
| 403 | `CLIENT_ID_UNSUPPORTED` | a create sent `data.id` (pointer `/data/id`) | spec p2/40 R11 |
| 400 | field codes (`required`, `type`, `unique`, `reference`, …) | the validator's messages, `source.pointer` at the field | R24, R26 (validator) |
| 403 | `READ_ONLY_COLLECTION` | `Collection '<name>' is read-only` | R25 |
| 401 | `UNAUTHORIZED` | `Authentication required` | step 2 |
| 403 | `FORBIDDEN` | `Insufficient permissions for <action> on <collection>` | the access stage (C34) |
| 403 | `DESTRUCTIVE_NEEDS_SESSION` | A PAT or a service principal's token (spec p4/02 C18) asked for a delete of a config item, a grant write, an access attribute change, or a guard setting: the change needs a signed-in session or an approved plan | spec p2/31 R49 |
| 403 | `MANAGED_BY_MODULE` | `Service principals are managed by their module`: an update or delete of a `SERVICE` user, an assignment of a service profile to another user, or a write of a service profile or of its system, object or field grant rows, by any caller (a platform admin included) and any platform writer but the module host; a grant row's delete with its deleted collection or field passes | kn-dev spec p4/02 C14, C15 |
| 403 | `FORBIDDEN` (`A personal access token is issued only on a signed-in session`) | `POST /{slug}/api/me/tokens` or `POST /{slug}/api/admin/users/{id}/tokens` on a PAT, a service principal's token or a missing `amr` (kn-edge's `pat-no-credential-issuance` refuses it first) | spec p2/01, spec p4/02 C18 |
| 404 | `NOT_FOUND` | `Collection '<name>' not found`; `Record '<id>' not found in collection '<name>'`; `Version '<n>' of record '<id>' not found in collection '<name>'`; `No handler for <METHOD> <path>` | R2, R5, spec p1/03 history, R3 |
| 404 | `TENANT_NOT_FOUND` | `Tenant not found: <slug>` | step 2 |
| 405 | `METHOD_NOT_ALLOWED` | `Method <METHOD> is not supported for this endpoint` | R3 |
| 406 | `NOT_ACCEPTABLE` | `The Accept header allows no supported JSON:API media type` (`source.header` `Accept`) | spec p2/40 (kn-jsonapi) |
| 409 | `TYPE_CONFLICT` | `Resource type '<sent>' does not match '<expected>'` (pointer `/data/type`) | spec p2/40 R10 |
| 403 | `EXPORT_INCOMPLETE_VISIBILITY` | The caller cannot read all of the selection; nothing is masked | spec p2/20 |
| 422 | `HIERARCHY_CYCLE` | `'<f>' cannot be the record itself or one of its descendants: that would make a cycle` (pointer `/data/relationships/<f>`), a `hierarchical` lookup | kn-dev spec p2/42 R15 |
| 409 | `ORG_NODE_ROOT` | `The root of the org tree cannot be <deleted / moved / retyped / suspended>`: a write of the root node that would delete it, give it a parent, change its type or suspend it; checked before every other check | kn-dev spec p9/01 R9 |
| 409 | `ORG_NODE_HAS_CHILDREN` | `The node has <n> children: only a leaf is deleted`, `meta.children` | kn-dev spec p9/01 R13 |
| 422 | `MEMBER_QUOTA_COLLECTION_INVALID` | A member quota's collection is not a tenant data collection, or only a module writes it, or (`meta.reason: owner-scope`) a portal quota's lookup owner is not portal scoped (pointer `/data/attributes/collection`) | spec p4/13 C5 |
| 422 | `MEMBER_QUOTA_WHERE_INVALID` | A member quota's `where` fails spec p2/06's definition check 7 (pointer `/data/attributes/where`) | spec p4/13 C5 |
| 400 | `AUTH_METHOD_NOT_SERVED` | An `auth-methods` user type (pointer `/data/attributes/userTypes/<i>`) or MFA rule (`/data/attributes/mfa/required`) no release serves | kn-dev spec p5/02 C2 |
| 400 | `AUTH_METHOD_PROVIDER_UNEXPECTED` | A `provider` on a sign-in method kind that names none (pointer `/data/attributes/provider`) | kn-dev spec p5/02 C3 |
| 409 | `AUTH_METHOD_DUPLICATE` | A second sign-in method of one kind (and provider), `meta.existing` the other row's name | kn-dev spec p5/02 C3 |
| 409 | `AUTH_METHODS_LOCKOUT` | The transaction would commit with no enabled `INTERNAL` sign-in method, `meta.userType` `INTERNAL`; a plan marks its `auth-methods` steps `blocked` with `blockedBy` | kn-dev spec p5/02 C3 |
| 422 | `MEMBER_QUOTA_LIMIT` | The collection already holds `quotas.member.max-per-collection` active member quotas, `meta.limit` | spec p4/13 C5, C20 |
| 422 | `ROOT_NOT_EXPORTABLE` | An existing export root outside the tenant's tree | spec p2/20 |
| 422 | `EXPORT_REFERENCE_UNRESOLVED` | A row has no unique natural key, or a reference no target | spec p2/20 |
| 422 | `EXPORT_PATH_UNREPRESENTABLE` | A natural key has no portable path | spec p2/20 |
| 503 | `EXPORT_LIMIT_EXCEEDED` | An `export.*` limit was passed; `meta.limit` names it | spec p2/20 |
| 422 | `TREE_INVALID` | A file of the tree is not an item, a sidecar, an overlay or the manifest; `meta` lists each problem | spec p2/31 |
| 422 | `TREE_EMPTY` | A `full` tree holds no item, which would delete everything | spec p2/31 |
| 422 | `OVERLAY_MISMATCH` | A `$knEnv` placeholder and the overlay disagree; `meta` names type, key and pointer | spec p2/31 |
| 422 | `ENV_VALUE_IN_BASE` | An authored item holds a literal at an `x-kn-env` position | spec p2/31 |
| 422 | `ITEM_NOT_WRITABLE` | A tree names an item the caller, or the approver, cannot write; `meta.items` lists them | spec p2/31 |
| 422 | `ICON_UNKNOWN` | An item the plan writes has an `x-kn-icon` member that names no icon of the set; `meta.problems` lists each member's pointer (core-authz `config_plan::icon_problems`) | kn-dev spec p8/14 R4 |
| 422 | `REFERENCE_UNRESOLVED`, `REFERENCE_CYCLE` | The tree's references do not resolve, or form a cycle | spec p2/31 |
| 409 | `IN_USE`, `REPLACE_PUBLIC_REFERENCE` | A delete or replace has dependants the tree keeps | spec p2/31 |
| 409 | `PLAN_STALE` | The tenant moved, or the request's flags are not the plan's; `meta.currentPlanDigest` | spec p2/31 |
| 409 | `PLAN_BLOCKED` | A reset in the plan cannot run; `meta.items` | spec p2/31 |
| 409 | `DESTRUCTIVE_NOT_ALLOWED` | The plan has destructive steps and `allowDestructive` is not set; `meta.steps` | spec p2/31 |
| 403 | `DESTRUCTIVE_NEEDS_SESSION` | A PAT needs an approval of the digest, or `config.apply.destructive-by-pat`; a guard setting needs a session or an approval | spec p2/31 |
| 500 | `APPLY_NOT_CONVERGED` | A step's live form is not the desired one; the apply rolled back | spec p2/31 |
| 422 | `APPLY_LIMIT_EXCEEDED` | A `config.apply.*` limit was passed; `meta.limit` names it | spec p2/31 |
| 422 | `BUNDLE_INVALID` | A bundle's seed records are not consistent (a dangling or cyclic reference, a duplicate key, an `id`, a collection that is neither the tenant's nor the tree's); `meta.problems` | spec p2/36 |
| 422 | `BUNDLE_REQUIREMENT_UNMET` | The platform or a required bundle does not meet the manifest's `requires`; `meta.requirement` | spec p2/36 |
| 403 | `CONFIG_MANAGED_BY_GIT` | `config.managed-by-git` is `block`: a user's config write outside an apply, or any bundle | spec p2/37 |
| 409 | `ID_CONFLICT` | `Resource id '<sent>' does not match '<expected>'` (pointer `/data/id`) | spec p2/40 R11 |
| 409 | `STALE_WRITE` | `This record was modified since you opened it. …` | R30 |
| 409 | `RANGE_OVERLAP` | `The period given by '<from>' and '<to>' overlaps another record of collection '<collection>' with the same key`, one `source.pointer` at the `from` field and one at `to` when it was sent, `meta.fields` the item's fields (key first); names no other record (restricted wording when a member is hidden) | p2/48 R9 (a Postgres exclusion constraint, SQLSTATE `23P01`) |
| 409 | `LEDGER_APPEND_ONLY` | `Entries of ledger '<collection>' are never changed or deleted`; an update, a delete or a cascade of an entry, and the database trigger's answer to a statement that skipped the pipeline | p10/04 R2, R3 |
| 409 | `LEDGER_UNBALANCED` | `The entries of posting '<key>' do not balance in every currency`; `meta.imbalance` the currencies that do not sum to zero; also an entry with no posting key | p10/04 R9 |
| 409 | `LEDGER_KEY_CONFLICT` | `The posting key was used for a posting with other content`, `/data/attributes/postingKey`; the same content replays `200` | p10/04 R14 |
| 409 | `LEDGER_ALREADY_REVERSED` | `The group was reversed already`, `meta.group` the reversing group | p10/04 R17 |
| 409 | `LEDGER_NOT_EMPTY` | `Collection '<collection>' holds records and cannot become a ledger` | p10/04 R1 |
| 409 | `NUMBER_RETAINED` | `A record that holds a gapless number is never deleted: void it by status`, `meta.field`; a delete or a cascade | p10/04 R27 |
| 409 | `NUMBER_NOT_NEXT` | `A supplied number of a gapless series must be past its counter`, `meta.field`; a platform write (an import) | p10/04 R27d |
| 409 | `SERIES_SCOPES_EXCEEDED` | `The series has as many scope values as it may`, `meta.field`; `records.auto-number.max-scopes-per-field` | p10/04 R30 |
| 400 | `seriesScopeRequired` | a number series' scope value is missing, at the scope field's pointer | p10/04 R25 |
| 400 | `ledgerZeroAmount`, `ledgerGroupNode`, `ledgerField`, `ledgerSealRule`, `ledgerPii`, `reservedField`, `ledgerRunningScope`, `ledgerRunningTooLarge` | a ledger's validation codes | p10/04 R1, R4, R9, R11, R21, R23 |
| 409 | `UNIQUE_VIOLATION` | `Unique constraint violation: field '<field>' in collection '<name>' already has value '<value>'`, `source.pointer` at the field | R26 (a race past the validator) |
| 409 | `REFERENCED_RECORD` | `Record '<id>' in collection '<name>' is still referenced by other records and cannot be deleted` | R27 |
| 409 | `QUOTA_EXCEEDED` | `Quota '<label>' allows <limit>; <used> in use` (a member quota: its `message`), `meta.kind` (`tenant`, `member` or `node`), `meta.quota`, `meta.limit`, `meta.used`, `meta.parentId` (a `per` quota); a member quota also `meta.entitlement`, `meta.owner`; a node quota (kn-dev spec p9/11 R7, stage 8c) `meta.entitlement` and `meta.orgNode`, or, for a cap above the caller's binding, `meta.scope: "ancestor"` with no node, limit or used | spec p2/06 C6: the pipeline's quota stage (8b) on a write that adds a counted row |
| 409 | `DEFAULT_VIEW_EXISTS` | `The collection already has a default view: '<id>'`, `meta.existing` (that view's id); nothing changes the other row | spec p2/28 R6: a `list-views` write with `isDefault` when its collection and owner already have one |
| 409 | `TIER_IN_USE` | `Tier '<code>' is in use`, `meta.tenants` (tenants on it), `meta.defaultTier` (whether `tenancy.default-tier` names it) | spec p2/06 Q3: `DELETE /{slug}/api/admin/tiers/{code}` |
| 409 | `CASCADE_TOO_LARGE` | `Deleting record '<id>' would delete more than <limit> records`, `meta.counts` | C22 |
| 413 | `PAYLOAD_TOO_LARGE` | `The request body is larger than <n> bytes` | the body passed `edge.request.max-body-bytes` (the tenant's value on a `/{slug}/api` route): kn-service's body-limit layer, before the route for a `Content-Length` over it, else when a streamed body passes it (spec p1/10 X13) |
| 415 | `UNSUPPORTED_MEDIA_TYPE` | `Content-Type must be application/vnd.api+json`; `… without parameters other than ext or profile`; `Unsupported extension '<uri>'` (`source.header` `Content-Type`; kn-jsonapi, on `POST` and `PATCH`) | spec p2/40 |
| 500 | `INTERNAL_ERROR` | `An unexpected error occurred` | R34 |
| 503 | `QUERY_TIMEOUT` | `The request took longer than the allowed time` | statement timeout, request deadline |
| 503 | `DATABASE_BUSY` | `The database is busy; retry shortly` | pool timeout, deadlock, serialization failure, a definition that changed twice |

`crates/core-api/src/error/snapshots/` holds every row rendered (`envelope_per_code`).

## Wire ids (kn-dev spec p10/09)

A path id that is no wire id of its collection is `404 NOT_FOUND` with `meta.reason` (`malformed`, `wrongIdPrefix`, `bareUuid`) and `meta.expectedPrefix`. A body linkage id that is not one is `400 INVALID_ID` on its pointer (`meta.reason`, `meta.expectedPrefix`). A filter value on `id` or a reference field is `400 INVALID_QUERY` with the same two members. A bare UUID is refused everywhere.

## Database errors (C23)

`core_query::constraint::kind` maps a `kn_db::DbError`: statement timeout → `QUERY_TIMEOUT`;
pool timeout, deadlock, serialization failure, lock timeout → `DATABASE_BUSY`; `42703` /
`42P01` → the stale-definition retry; `23505` → `UNIQUE_VIOLATION`; `23P01` → `RANGE_OVERLAP`; `23503` on delete →
`REFERENCED_RECORD`, on insert or update → `400 reference` at the field. A constraint name maps
to its field by computing every field's constraint name from the definition (user tables:
`kn_db::ddl::names`; system tables: the Postgres default names), never by parsing it; an
unmapped constraint, an RLS refusal and a data error on a list are defects: `500`, logged. So a
system collection's one-field natural key is `"unique": true` in its package file, and its
constraint keeps the name PostgreSQL gives it; `authz_it::natural_keys` fails on one that is not.

## Adding a code

1. Add the wording to `WORDING` in `crates/core-api/src/error.rs` (a `CODE` or `CODE.variant`
   key; `{name}` placeholders) and the code to `CODES`.
2. Add a constructor or a `From` arm that produces it.
3. Run the tests: `every_code_has_wording` fails until both lists agree; `envelope_per_code`
   records the new row (`cargo insta review`).
4. Add the code to kn-protocol's `errors.yaml` and to this table.

Reserved collection names and migration route ownership now read the same
`kn_routes::ApiPrefixes::contract()` list. A non-core service target under a tenant API
prefix must match that prefix owner; an unlisted or differently owned prefix refuses
the entire route migration without a write or event (p2/13).

The internal tenant document includes its committed display `name` (protocol #55), allowing
identity page titles to follow tenant metadata without a separate product-name setting.

## Slot codes (spec p2/34)

Field errors on `ui-slot-assignments`, status 400: `slotViewMismatch`, `slotScope`, `slotSetupCode`,
`slotRendererMissing` (kn-dev spec ops/ui-portability R8),
`slotDuplicate`, `slotTargetInactive`. The last also answers a `ui-views` write that would unpublish
or deactivate an assigned view.

## Rollup and auto-number codes (spec p2/27)

| Code | Status | Meaning |
|---|---|---|
| `ROLLUP_INVALID` | 400 | A rollup that does not check on save, at `/data/attributes/rollup`. |
| `AUTO_NUMBER_INVALID` | 400 | An auto-number configuration that does not check on save, at `/data/attributes/autoNumber`. |
| `ROLLUP_OVERFLOW` | 422 | A child write whose `SUM` passes `numeric(28,10)`; `meta.field` names the rollup, and nothing is stored. |

## Validation rule codes (spec p2/26)

| Code | Status | Meaning |
|---|---|---|
| `VALIDATION_RULE_FAILED` | 422 | A true `ERROR` rule. One error object per rule, in name order, `meta.rule`, at `errorField` or `/data/attributes/_record`. An error at a field hidden from the caller is the uniform `403` |
| `VALIDATION_RULE_ERROR` | 422 | An `ERROR` rule failed at run time; `meta.rule`, `meta.diagnostics`. A `WARNING` rule that fails reports in `meta.validationWarnings` and blocks nothing |
| `VALIDATION_RULE_LIMIT` | 409 | A create past `metadata.validation-rules.max-per-collection`; `meta.limit`. Inactive rules count |
| `RECORD_SEALED` | 409 | An update or delete of a record a seal rule seals (spec p2/47): `detail` is the rule's `errorMessage`, `meta.rule`, `meta.collection`, `meta.fields` (absent on delete). Answered before the stale-write check and `RECORD_LOCKED`; never names the override permission |
| `SEAL_RULE_ERROR` | 409 | A seal rule failed to evaluate, so the write is refused; `meta.rule`, `meta.diagnostics`. No override reaches it |
| `SEAL_RULE_LIMIT` | 409 | A create past `metadata.seal-rules.max-per-collection`; `meta.limit`. Inactive rules count |
| `TRANSITION_NOT_ALLOWED` | 409 | A firing whose record is not in a `from` state of the transition, or whose transition is `approvalOnly` (spec p10/01): `meta.state`, `meta.transition`, `meta.allowedTransitions` (names only). Answered after the seal, the lock and the stale-write check, before the permission |
| `TRANSITION_GUARD_FAILED` | 422 | The transition's guard is false on the record as the firing would leave it; `detail` is the author's `guardMessage`, `meta.lifecycle`, `meta.transition` |
| `TRANSITION_GUARD_ERROR` | 409 | The guard could not be evaluated, so the firing is refused (fail closed); `meta.lifecycle`, `meta.transition` |
| `LIFECYCLE_LIMIT` | 409 | An activation past `lifecycles.max-per-collection`; `meta.limit` |
| `transitionManaged` (field code) | 400 | A write that changes a field an active lifecycle binds, or a create naming a state outside `createStates`, at `/data/attributes/<field>` |

A rule that does not check answers `400 FORMULA_INVALID` at `errorConditionFormula`. A field change
that would break a rule answers it at `fieldType` or `active`, with fixed diagnostics: a field writer
may not read rules, so no rule text reaches the answer. A `400` or `422` from a definition that has
moved since the request read it is retried once from the database (C21).

## Conditional fields (kn-dev spec p8/13)

| Code | Status | Meaning |
|---|---|---|
| `notApplicable` | 400 | A field whose `applicableWhen` is false or null on the merged record holds a value, at `/data/attributes/<field>`, detail `Field does not apply to this record`. A write that sets it to `null` passes (Q1); a create's default that does not apply is left out instead |
| `nullable` | 400 | A `required` conditional field that applies is blank on the merged record (stage 8a′, not stage 7) |
| `VALIDATION_RULE_ERROR` | 422 | A condition that fails to evaluate; `meta.field` the conditional field, `meta.diagnostics` |

A condition that does not check answers `400 FORMULA_INVALID` at `/data/attributes/applicableWhen`
(`SELF_REFERENCE`, `PROTECTED_FIELD`, `RETURN_TYPE`, …); a cycle through conditions and formula
sources `400 VALIDATION_FAILED` there; a condition on a system, package, computed or
system-maintained field `400 VALIDATION_FAILED`. A field a condition reads is a restricting
reference (`409 IN_USE`). Stage 8a′ errors answer after stage 7 and 8 errors and after rule errors.
A caller who may not read a source of the condition, or the conditional field itself, gets the field
gate's `403 FORBIDDEN` for the other side (`core_authz::field_access::condition_refused`).

## Atomic operations (kn-dev spec p10/02)

`POST /api/operations` (`ext="https://jsonapi.org/ext/atomic"`). Each operation is the single write
as the caller, so its errors are the single route's, with `source.pointer` prefixed
`/atomic:operations/<i>` and `meta.operation` `<i>` (`meta.lid` when it names one); the status is the
first error's. `meta.operation` of `OPERATION_NEEDS_APPROVAL` is the string `atomic-operations`.

| Status | Code | When |
|---|---|---|
| 400 | `required`, `enum`, `minItems`, `maxItems` (`meta.limit`), `pattern`, `type` | The document's shape (R2, R3), at `/atomic:operations[/<i>/…]` |
| 400 | `lidDuplicate`, `lidUnresolved`, `unsupportedOperation` | A `lid` declared twice or used before its `add`; a relationship operation or an `href` (R3, R4) |
| 400 | `pattern` (`source.header` `Idempotency-Key`), `INVALID_QUERY` (`dryRun`) | A malformed key; `dryRun` other than `true` or `false`; a key with `dryRun` (R15, R16) |
| 403 | `CLIENT_ID_UNSUPPORTED` | A client `id` on an `add` |
| 403 | `FORBIDDEN` | A collection that needs its own transaction preparation (users, profiles, UI input), at its operation (R9) |
| 409 | `TYPE_CONFLICT` | A `lid` used with another type |
| 409 | `IDEMPOTENCY_KEY_REUSED` | The key was used with another body (R18) |
| 413 | `PAYLOAD_TOO_LARGE` (`meta.limit`) | Over `atomic.max-body-bytes` |
| 415 | `UNSUPPORTED_MEDIA_TYPE` | The `Content-Type` does not carry the extension (R1) |
| 422 | `ATOMIC_TOO_LARGE` (`meta.limit`) | More records written than `atomic.max-written-rows` (R20) |
| 422 | `ATOMIC_DDL_MIXED` | A `collections` or `fields` operation next to any other (R24) |
| 503 | `DATABASE_BUSY` (`Retry-After`) | A deadlock or lock timeout; nothing is written, retry with the same key (R21) |
| 504 | `ATOMIC_TIMEOUT` (`meta.limit`) | Past `atomic.deadline-ms`; nothing is written (R20) |

Top-level `meta` of an error answer: `skipped` (operations not run because a `lid` they use was
declared by a failed `add`) and `errorsTruncated` (the pass stopped at `atomic.max-errors`).

## Derived values (kn-dev spec p8/16)

| Code | Status | Meaning |
|---|---|---|
| `computed` | 400 | A writer that derives sent a value for a non-editable derived field, at its pointer, detail `A derived field's value is the server's; it cannot be supplied` (R10). An editable one keeps the caller's value |
| `FORBIDDEN` | 403 | The write would derive a field from a source the writer may not read (a field the expression or a lookup's reference reads, a lookup's target field or target row): `meta.reason` `derivedSourceHidden`, pointer `/data/attributes/<derived field>` unless that field is hidden too (R14). Checked for every derivation the write runs, before any is derived |
| `DERIVED_VALUE_ERROR` | 422 | The expression failed at run time: `meta.diagnostic` the engine's code, `meta.field` and the pointer the derived field; neither when the writer may not read the derived field (R13, R15) |

A derivation that does not check answers `400 FORMULA_INVALID` at `/data/attributes/derive`
(`RETURN_TYPE`, `SELF_REFERENCE`, `PROTECTED_FIELD`, a compile diagnostic); a lookup that is not
one `400 VALIDATION_FAILED` at `/data/attributes/derive/lookups/<name>`; derivations that form a
cycle (through each other, formula sources and lookup references) `400 VALIDATION_FAILED` at
`derive`; a `derive` on a system, package, computed, system-maintained, encrypted, multi-valued or
conditional field, or on one with a `defaultValue`, `400 VALIDATION_FAILED`. A change to another
field that would break a derivation answers at that change's attribute. A field a derivation reads,
in its collection or as a lookup's target field, cannot be deleted or deactivated: `409 IN_USE`
(`core_metadata::derive`). A derived value that then fails stage 7, a rule (8a) or a condition
(8a′) answers at the derived field's pointer like a value the caller sent. A rollup over a FORMULA
field answers `400 ROLLUP_INVALID` with `meta.reason` `A formula has no column; use a derived
field` (C6).

## Route codes (spec p2/33)

`routePathReserved`, `routePathCollision`, `routeNameReserved`, `routeTargetUnavailable`,
`routeTargetInvalid`, `routeParamUnbound`, `routePermissionUnknown`, `routeExternalInvalid`,
`routeAreaUnknown`, `routeSetupCode`, `routeRendererMissing` (kn-dev spec ops/ui-portability R8) and `routeSetupPermission` (also a non-setup-grade name on a
setup row, spec p2/41) are field codes of a
`ui-routes` write, under `400 VALIDATION_FAILED`. Each row's meaning is in
[`ui-routes.md`](ui-routes.md).

## Formulas over related records (kn-dev spec p8/40)

A path in a formula (`account.region`) follows to-one references. A save that refuses it is
`400 FORMULA_INVALID` with `meta.diagnostics`, each with a position:

| Diagnostic | Meaning |
|---|---|
| `UNKNOWN_FIELD` | No such field, or one (or a target collection) the author may not read: the two are not told apart |
| `RELATED_REFERENCE` | A segment before the last is not a reference to one record of one collection |
| `RELATED_FIELD` | The path ends on a formula field |
| `PROTECTED_FIELD` | The path ends on an encrypted or secret field, or a field of `DEFINED_VALUES` |
| `RELATED_LIMIT` | More relationships than `formulas.related.max-depth`, or more distinct paths than `formulas.related.max-paths` |
| `RELATED_UNAVAILABLE` | The surface reads no related record: `applicableWhen`, display rules, seal rules, lifecycle guards, approval and flow conditions, decision tables, a form's `visibleWhen`. Also a path added to a formula field such a surface reads: the message names that reader |

On a read a formula field that needs a record the caller cannot open is `null` with
`meta.formulaErrors.<field>.code` `RELATED_NOT_READABLE`; past `formulas.related.timeout-ms` it is
`RELATED_TIMEOUT`. A validation rule over a record the writer cannot open refuses the write with
`403 FORBIDDEN`, `meta.reason` `ruleSourceHidden`, and says nothing of the rule; past the timeout it
is `422 VALIDATION_RULE_ERROR`. A field a path reads cannot be deleted: `409 IN_USE`.

## Icon names (kn-dev spec p8/14)

`iconUnknown` is a field code of a write of any config type whose schema marks a member
`x-kn-icon` (a route, menu or menu item, setup category, hierarchy level, collection, field or
global picklist value), under `400 VALIDATION_FAILED`, at the member's own pointer
(`/data/attributes/items/2/icon`, `/data/attributes/picklist/values/0/icon`): the name is not a
name, alias or listed `flag:<code>` of kn-protocol `ui/icons/icon-names.json`
(`core_metadata::icons`). A name the stored row already holds at that pointer is not judged again.
A config plan answers `422 ICON_UNKNOWN` instead.

## Value formats and field display (kn-dev spec p8/14 PR 2)

`formatMismatch` is a field code under `400 VALIDATION_FAILED` of a write that stores a value
format: a field's `display.format`, a list view's `columnDisplay.<column>.format` and a metric's
`format` (`core_metadata::value_format`, `value_display`). It points at the member that does not
fit its kind (`/data/attributes/display/format/currencyDisplay`), at `minDigits` when it is above
`digits`, at `unit` when it is not a unit of its kind, at `display/format/kind` when the field's
type does not take the kind (R18), and at `display/valueIcon` on a field that is not text or a
picklist (R21). A display rule's `when` that does not compile, does not return BOOLEAN or reads an
encrypted field is `FORMULA_INVALID` at `/data/attributes/display/rules/<i>/when`, its
diagnostics in `meta.diagnostics` (R22). `columnUnknown` is a `list-views` field code at
`/data/attributes/columnDisplay/<key>` for a key that is not one of the view's columns (R24).

## View codes (spec p2/29)

| Code | Status | Meaning |
|---|---|---|
| `VIEW_NOT_FOUND` | 404 | Unknown, unpublished, inactive, foreign or denied view: one envelope for all of them, so a caller cannot tell which |
| `VIEW_INVALID` | 422 | A save refused: one error per diagnostic, `source.pointer` under `/data/attributes/definition`, the validator's code in `meta.diagnostic` |
| `VIEW_TOO_LARGE` | 413 | The definition is over the effective byte limit |
| `VIEW_CHROME_OUTLET` | 400 | Spec p2/41 R24: at `/data/attributes/definition`. A `kn.outlet` outside a view of area `setup`, a second one, or a write that leaves the published `core.chrome.setup` without exactly one outlet, or with it under a `visible` condition or in a slot its block mounts conditionally (the slot's `conditional`) |
| `VIEW_AUTHOR_NOT_PERMITTED` | 403 | Spec p2/41 R16: one error per placement the author could not do themselves, `source.pointer` at the node, action or target; nothing written ([`ui-routes.md`](ui-routes.md) → Author limits) |

`viewNameReserved` (spec p2/41 R29) is a field code of a `ui-views` write under `400
VALIDATION_FAILED`, at `/data/attributes/name`: an API caller may not create a view named under
`core.` or an embedded module's prefix (`<id>.` and the id without `kn-`); only a package install
or a reset does (`core_views::is_reserved_view_name`). `categoryBlank` is a field code of a
`ui-setup-categories` write: a blank `displayName` or `group`.

The record block rules (spec p2/34) add the diagnostics `VIEW_FIELD_UNKNOWN`,
`VIEW_FIELD_DUPLICATE` and `VIEW_FORM_REQUIRED_FIELD_MISSING` under `VIEW_INVALID`. A node's
`visibleWhen` (spec p8/24) adds `VIEW_WHEN_SCOPE`, `VIEW_WHEN_INVALID` (the formula diagnostics
in `meta.diagnostics`), `VIEW_WHEN_REQUIRED_HIDDEN` and `PROTECTED_FIELD`.

A stored definition over the current limit, or a broken admission proof, answers `503`. A caller
without `API_ACCESS` gets `403`, and an unauthenticated one `401`, before any view is looked at.

## Flow codes (spec p3/02)

A `flows` write's field checks answer `400` with constraint codes ([`flows.md`](flows.md) → What a
save checks): `reference` at `/data/attributes/trigger/type`, the configSchema's codes under
`/data/attributes/trigger/config/`, `reference`, `required`, `runAsInactive` or `runAsNotPermitted` (spec p3/06 C17) at `/data/attributes/runAs`, `unique` at `/data/attributes/name`,
`flowInputSchemaMissing` at `/data/attributes/inputSchema`, `format` for a schema outside spec
p1/04's subset. A webhook flow (spec p3/14) adds `reference`, `webhookSecretUnavailable` and
`runAsNotPermitted` at `/data/attributes/trigger/config/secret`. A `flow-tools` write adds `toolKeyReserved`, `toolSchemaFromFlow` and
`flowInputSchemaMissing`; a tool of a package kind written by an API caller is `403 FORBIDDEN`.

When every field passes, the definition's problems are `422`, one error object each, all at once,
`source.pointer` the member under `/data/attributes/definition`:

| Code | Meaning |
|---|---|
| `FLOW_DEFINITION_INVALID` | A member the language refuses that no other code covers |
| `FLOW_START_UNKNOWN` | `startAt` names no state of its machine |
| `FLOW_TARGET_UNKNOWN` | A `next`, choice target, `default` or catcher `next` names no state of its machine |
| `FLOW_STATE_EXIT` | A non-terminal state with neither or both of `next` and `end` |
| `FLOW_STATE_UNREACHABLE` | No path from `startAt` |
| `FLOW_STATE_TYPE_UNKNOWN` | A `type` outside the language |
| `FLOW_STATE_TYPE_UNAVAILABLE` | `wait`, until slice p3/08 |
| `FLOW_TOOL_UNKNOWN` | A task's `tool` names no `flow-tools` row |
| `FLOW_TOOL_NOT_USABLE` | The tool's `triggerTypes` leaves out the flow's trigger type |
| `FLOW_PARAMETERS_INVALID` | A literal parameter fails the tool's `inputSchema`, a required one is absent, or an unknown one is sent (`meta.constraint`) |
| `FLOW_PATH_INVALID` | A `.$` value or path that is not a query of the subset, or not singular where one must be |
| `FLOW_LIMIT_EXCEEDED` | A `flows.definition.*` limit (`meta.limit`, `meta.setting`) or a tool's `maxTimeoutSeconds` (`meta.limit`) |
| `FLOW_NOT_RUNNABLE` | `active: true` with a task whose tool kind has no engine yet (subflow tools until p3/03) |

A record tool's call (spec p3/06, [`flows.md`](flows.md) → Record tools) answers like the route it
stands for, plus `403 FLOW_ACCESS_DENIED` (`Flows may not <action> <collection>`) for a collection
whose `flowAccess` does not allow the tool, and `401` for a run whose actor is no `ACTIVE` user of
the tenant.
The tool raises the flow error its answer names (`Record.NotFound`, `.Forbidden`, `.Invalid`,
`.RuleFailed`, `.Conflict`, `.QuotaExceeded`, `.QueryInvalid`, `.Busy`, `.ActorUnavailable`; a
statement timeout is `States.Timeout`), with `details` of codes and pointers and never a value.

## Field security (spec p2/24)

- A write naming a restricted field: `403 FORBIDDEN`, one error per sorted `source.pointer`, detail
  `Insufficient permissions for <action> on <collection>`, no value. `If-Match` from a caller who
  cannot read `updatedAt` has `source.header: If-Match`.
- `409 UNIQUE_VIOLATION` on a key with a restricted member names no field and no value, and has no
  `source.pointer`.
- `CASCADE_TOO_LARGE` leaves out `meta.counts` when the plan crosses a hidden reference.
- `IN_USE` leaves out a dependant reached through a hidden field, and then its counted detail.

## Field protection (spec p2/21)

- A value that does not open has no code: the response stays `200`, the value is left out and the
  resource's `meta.unavailableFields` names it. A formula reading it is suppressed, value and
  diagnostic.
- A filter, sort, group or unique key on an encrypted field: `400 VALIDATION_FAILED`, detail
  `Field '<name>' is encrypted and cannot be queried`. A `secret` field reads as an unknown field.
- A change of `encrypted` or of the `secret` class after creation: `400 VALIDATION_FAILED`.
- A formula that reaches a secret: `FORMULA_INVALID`, diagnostic `SECRET`.
- No message, on any path, holds a value of a protected field.

## Credentials vault (spec p3/05, `docs/vault.md`)

| Status | Code | When |
|---|---|---|
| 400 | `credentialTypeNotAllowed` (field code, pointer `/data/attributes/credentialType`) | The type's `scopes` do not hold the owner (`tenant`, or `platform` on `/{slug}/api/admin/platform-credentials`) |
| 400 | `credentialTypeInvalid` (field code) | A `credential-types` write outside `credential-type-schema.v1` (a `format` other than `uri` or `hostname`, for one), at the member's pointer; or a credential whose stored type breaks it, at `/data/attributes/credentialType` |
| 400 | field codes (`type`, `additionalProperties`, `required`, `pattern`, …, `maxBytes`; pointer `/data/attributes/secret…`) | A secret that does not match the type's `secretSchema`, or longer than `vault.secret.max-bytes`: the detail is static and never quotes the value or the schema |
| 403 | `FORBIDDEN` (`Platform credentials need a signed-in session`) | A platform credential route called with a PAT or without `amr: oidc` (C11; kn-edge refuses it first) |
| 403 | `FORBIDDEN` | A `VIEW_CREDENTIALS` holder tests a credential: tests need `MANAGE_CREDENTIALS` |
| 400 | `format` (pointer `/data/attributes/secret/key`) | A `webhook-secret` key whose base64 does not decode to 24 to 64 bytes (spec p3/14 C2) |
| 400 | `runAsNotPermitted` (pointer `/data/attributes/secret` or `/data/attributes/properties/flow`) | Setting a `webhook-secret` or changing its `flow` when the writer's profile does not cover the bound flow's run-as user (spec p3/14 C4) |
| 409 | `IN_USE` | Deleting a credential a reference names: a config item's `x-kn-ref`, a webhook flow's `trigger.config.secret`, or for a platform credential `notify.smtp.credential`; deactivating, clearing or rebinding a credential an active webhook flow names (spec p3/14 C3) |
| 409 | `TYPE_MISMATCH` (pointer `/data/type`) | A credential-test document whose type is not `credential-tests` or `platform-credential-tests` |
| 422 | `CREDENTIAL_TYPE_NOT_TESTABLE` | The credential's type has no test; no budget is spent |
| 429 | `CREDENTIAL_TEST_TOO_SOON` (`Retry-After`) | The credential was tested less than `vault.test.min-interval-seconds` ago, or the owner ran `vault.test.max-per-minute` tests this minute; nothing is spent |
| 503 | `SERVICE_UNAVAILABLE` (`Retry-After`) | An `smtp-login` test while kn-notify is not configured or does not answer; no test row is recorded |

A test that runs answers `201` with its row, whatever the destination said: the row's `status` is
`PASSED` or `FAILED` and its `code` one of `OK`, `REJECTED`, `INSUFFICIENT_ACCESS`,
`UNEXPECTED_ANSWER`, `UNREACHABLE`, `DESTINATION_BLOCKED`, `TLS_REQUIRED`, `TLS_FAILED`,
`TIMEOUT`, `SECRET_MISSING` or `SECRET_UNAVAILABLE` (kn-protocol `credential-test.v1`); any other
code kn-notify sends is recorded as `UNEXPECTED_ANSWER`. The destination's body is never
stored or echoed.

The internal capability route `POST /internal/vault/capabilities/notify.smtp/reads` (kn-notify
only) answers `422` with `CREDENTIAL_UNAVAILABLE` (no such credential, another type, inactive, no
secret, or a secret that does not open), `CREDENTIAL_NEEDS_TLS` (`notify.smtp.tls` is `none`) or
`CREDENTIAL_BINDING_MISMATCH` (the credential's `host` is not `notify.smtp.host` after
normalization); `404 NOT_FOUND` for another capability. No error carries a value, a name of a
secret part or an envelope.

## Webhook receiver (spec p3/14)

`POST /{slug}/hooks/{flow}` is not JSON:API: Standard Webhooks, answered with RFC 9457 problem
documents holding only `type` (`about:blank`), `title` (the reason phrase), `status` and, for a
`400`, `errors: [{pointer, code}]` (a pointer into the body, a constraint code). `202` has no
body. `401` carries `WWW-Authenticate: StandardWebhooks` for every reason; `503` carries
`Retry-After`. [`flows.md`](flows.md) → Webhook flows has the order of checks.

## Module signing keys (kn-dev spec p4/02, `docs/runbooks/module-signing.md`)

| Status | Code | When |
|---|---|---|
| 403 | `FORBIDDEN` (`Module signing keys need a signed-in session`) | A `module-signing-keys` or `module-signing-key-rotations` route called with a PAT, a principal token or without `amr: oidc` (C5; the edge refuses it first, route tag `session-only`) |
| 403 | `FORBIDDEN` | The caller is not a platform admin |
| 400 | `INVALID_PAYLOAD` (pointer `/data/attributes/<name>`) | A rotation body without `purpose`, with a `purpose` other than `module-call` or `principal-grant`, a non-boolean `emergency`, a `reason` over 500 characters, or any other attribute |
| 409 | `TYPE_MISMATCH` (pointer `/data/type`) | A rotation document whose type is not `module-signing-key-rotations` |
| 403 | `CLIENT_ID_UNSUPPORTED` (pointer `/data/id`) | A rotation document with an `id` |
| 409 | `ROTATION_TOO_SOON` | A non-emergency rotation less than `modules.signing.min-rotation-interval-seconds` after the ring's last rotation of any kind (C3); nothing changes |
| 503 | (no body, `Retry-After: 1`) | `GET /api/modules/.well-known/jwks.json` or the grant JWKS before the replica's rings loaded (the startup task `module signing keys`) |

The JWKS routes are not JSON:API: `GET /api/modules/.well-known/jwks.json` answers an RFC 7517 JWK
Set (`application/jwk-set+json`) and `304` to a matching `If-None-Match`;
`GET /internal/modules/principal-grant-jwks` answers `401` without the internal token. No answer
carries a private member or an envelope.

## Module installs (kn-dev spec p4/03, `docs/modules.md` → Installs)

| Status | Code | When |
|---|---|---|
| 409 | `MODULE_ALREADY_INSTALLED` (`meta.tenantModule`) | A plan or apply of an install of a module the tenant has; also a lost race on the unique index |
| 422 | `MODULE_ID_MISMATCH` | An upgrade to another module's version |
| 409 | `MODULE_VERSION_WITHDRAWN` | An install of, or upgrade to, a withdrawn registry version |
| 409 | `MODULE_VERSION_IN_USE` (`meta.tenantModule` for a tenant version) | `DELETE` of a version an install uses |
| 403 | `MODULE_CONSENT_NEEDS_SESSION` | An apply, or an enable, without `amr: oidc` |
| 409 | `MODULE_ENABLE_BLOCKED` (`meta.blockers`) | An enable whose tenant checks fail |
| 422 | `TIER_NOT_ALLOWED` | A `system`- or `platform`-tier version |
| 422 | `MODULE_ID_RESERVED` (`meta.id`, `meta.pointer` `/id`) | A registration of an id the seed holds or ever held (spec p4/13 C8) |
| 409 | `PLAN_STALE` (`meta.currentPlanDigest`), `PLAN_BLOCKED` (`meta.blockers`), `DESTRUCTIVE_NOT_ALLOWED` (`meta.steps`), `QUOTA_EXCEEDED` | As spec p2/31 and p2/06 |
| 503 | `SCHEMA_BUSY` (`Retry-After`) | spec p2/31's lock budget: an apply, or an enable or disable, that waits past `config.apply.lock-timeout-ms` for the tenant guard (kn-dev spec p4/03 C23) |
| 400 | `INVALID_PAYLOAD` / `immutable` | A `PATCH` of any attribute but `enabled` |

Kn-dev spec p4/13 adds the plan blocker `ENTITLEMENTS_WRITER_CONFLICT` (`meta.writer`, at
`/permissions/objects/<n>`): another install's consent already writes `user-entitlements`.

Plan blockers and warnings, and `lastError`'s notice codes (`MODULE_NOTICE_REFUSED` with
`meta.status`, `MODULE_NOTICE_UNDELIVERED`), are kn-dev spec p4/03 Annex D's.
Kn-dev spec p4/07 adds the plan blockers `MODULE_PORT_IN_USE` (`meta.dependants`: a provider's
uninstall or upgrade while an enabled install requires its port, C5) and
`MODULE_TEMPLATE_KEY_NOT_OWN` (`meta.type`, `meta.key`, `meta.file`: a packaged template outside the
module's namespace, C29), kn-dev spec p6/01 adds `MODULE_COLLECTION_NOT_OWN` (`meta.type`,
`meta.key`, `meta.file`, `meta.collection`: a packaged validation rule on a collection the package
does not create, C9), and the manifest constraints `portNamespace` and `portSelf`
(`422 INVALID_MANIFEST`, C1). `PORT_UNAVAILABLE` (spec p4/03 C12) keeps its code; `PORT_CONFLICT`
is never built (C4).

Port calls (`POST /{slug}/api/port-calls`, kn-dev spec p4/07 C8–C12, `docs/modules.md` → Ports and
the broker):

| Status | Code | When |
|---|---|---|
| 403 | `FORBIDDEN` | The caller is not the `SERVICE` principal of an install |
| 409 | `MODULE_NOT_ACTIVE` | The calling install is not `active` |
| 400 | `INVALID_PAYLOAD`, `pattern`, `maxBytes` (`meta.maxBytes`), `minValue`, `maxValue` | A missing, unknown or ill-typed member, at its pointer; `input` over `modules.ports.max-payload-bytes` |
| 403 | `PORT_NOT_DECLARED` (`meta.port`) | The port is not in the `requires` of the caller's last apply |
| 429 | `RATE_LIMIT_EXCEEDED` (`Retry-After`) | Past `modules.ports.max-calls-per-minute` for the install |
| 503 | `PORT_PROVIDER_UNAVAILABLE` (`meta.port`, `meta.reason`: `no-provider`, `not-active`, `degraded` with `Retry-After`, `not-deployed`, `unreachable`) | No provider to call, or it could not be reached (also its `502`, `503`, `504`) |
| 422 | `PORT_OPERATION_UNKNOWN` (`meta.port`, `meta.op`) | The provider's version has no such operation |
| 504 | `PORT_TIMEOUT` (`meta.port`) | The call's deadline passed |
| 502 | `PORT_ANSWER_INVALID` (`meta.port`, `meta.status` or `meta.reason`: `shape`, `too-large`) | Another status, or a body of neither shape or over the cap |

The module route proxy (`/{slug}/modules/**`, kn-dev spec p4/06 C13–C17; JSON:API error documents
although the route is outside `/api`):

| Status | `code` | When |
|---|---|---|
| 401 | `UNAUTHORIZED` | No verified assertion; a `required` route's caller is not `ACTIVE`; a stream without the access token's claims |
| 403 | `FORBIDDEN` | `amr` `service` on any module route; a caller without `API_ACCESS` or the route's permission |
| 400 | `INVALID_PATH` | A rest holding `%2F` or `%5C`; a path or query that cannot be signed as it would be sent |
| 404 | `NOT_FOUND` | No `active` install of the module, or no route for the path and method |
| 415 | `CONTENT_ENCODING_UNSUPPORTED` | A request `Content-Encoding` other than `identity` |
| 413 | `PAYLOAD_TOO_LARGE` | A body over the route's cap |
| 408 | `REQUEST_TIMEOUT` | The request body did not arrive within the route's `timeoutMs` |
| 503 | `MODULE_BUSY` (`Retry-After: 1`) | A call, public-call, stream or buffered-bytes cap is reached |
| 503 | `MODULE_UNAVAILABLE` (`Retry-After`) | The install's breaker is open (kn-dev spec p4/04 C27) |
| 503 | `MODULE_SIGNING_UNAVAILABLE`, `MODULE_TOKEN_UNAVAILABLE` (`Retry-After: 1`) | The call cannot be signed, or no principal token |
| 504 | `MODULE_TIMEOUT` | No status line (or handshake) within the route's `timeoutMs` |
| 502 | `MODULE_UNREACHABLE` (`meta.reason`: `CONNECT`, `TLS`, `BLOCKED`, `RESET`) | The call could not be made |
| 502 | `MODULE_ERROR` (`meta.status`) | The module answered `5xx` |
| 502 | `MODULE_CALL_REFUSED` | The module answered `401` on a `required` route |
| 502 | `MODULE_RESPONSE_INVALID` (`meta.reason`: `STATUS`, `CONTENT_TYPE`, `CONTENT_ENCODING`, `TOO_LARGE`, `HANDSHAKE`) | The module's answer cannot be passed on |
| 502 | `MODULE_ANSWER_REFUSED` (`meta.route`: the route's key) | The module's answer on a route that declares a redirect answer is not a JSON:API document with an `https` URL to a declared host, or is over 16 KiB (kn-dev spec p4/12 C19); or, on a `principal` route, the answer's headers or body hold a token the call carried (kn-dev spec p5/01 C25 (6)) |

## Record access (kn-dev spec p6/04 C6, `crates/kn-core/src/internal/record_access.rs`)

`POST /internal/modules/record-access` answers plain JSON, not JSON:API (an internal route):

| Status | `code` | When |
|---|---|---|
| 401 | — | No or a wrong `KN_INTERNAL_TOKEN`; the forwarded assertion fails a check, names a module without a non-withdrawn distribution version declaring `recordAccess`, or a tenant that is not routable |
| 400 | `INVALID_PAYLOAD` | The body is not exactly `{assertion, collection, records (1–100), action}` (a `tenant` or `user` member included) |
| 403 | `RECORD_ACCESS_REFUSED` | The call kind may not ask this: a `SYSTEM` caller, another path, `exists` on a route or port call, `read` or `update` on a job call |
| 503 | (the record routes' busy answer) | `exists` while the tenant's authorization is reloading: kn-files' sweep stops and asks again on its next run, since `collectionExists: false` deletes for good |

kn-files' own codes (`ATTACHMENT_*`, `FILES_*`) are kn-protocol `errors.yaml`'s; kn-files answers
them, core never does.


## Bulk record jobs (kn-dev spec p6/09, `crates/kn-core/src/bulk_jobs.rs`)

The create (`POST /{slug}/api/bulk-jobs`) answers in C6's order, the first failure answering and
nothing written. File errors point at `/data/attributes/file/content` and never quote a cell.

| Status | Code | When |
|---|---|---|
| 400 | `enum` (pointer `/data/attributes/file/mediaType`) | A `file.mediaType` other than `text/csv`, `application/json`, `application/vnd.openxmlformats-officedocument.spreadsheetml.sheet` |
| 400 | `contentEncoding` (field code) | `file.content` is not standard base64 with padding (RFC 4648 §4) |
| 400 | `reference` (pointer `/data/attributes/collection`) | No such collection, or one the caller cannot read: the same answer |
| 400 | `bulkCollectionNotAllowed` (field code, `/data/attributes/collection`) | A system collection |
| 400 | `reference`, `bulkMatchFieldNotUnique`, `bulkMatchFieldNotAllowed` (`/data/attributes/matchField`) | An unknown or hidden match field; one not unique on its own; any match field on `insert` (C7) |
| 400 | `bulkDelimiterNotAllowed` (`/data/attributes/delimiter`) | A delimiter with a file that is not CSV |
| 400 | `bulkFileInvalid` (`meta.row`, `meta.reason` `too-large`) | The file cannot be read as its format, or an `.xlsx` past the row, column, inflated-byte or entry caps (C8) |
| 400 | `bulkFileEmpty` | No data row |
| 400 | `bulkColumnUnknown`, `bulkColumnNotWritable`, `bulkColumnProtected`, `bulkColumnDuplicate`, `bulkColumnNotAllowed` (`meta.column`) | A column naming no visible field; a field the caller cannot write; an `encrypted` or `secret` field; a repeated column; `id` on `insert` or a non-match column on `delete` |
| 400 | `bulkMatchColumnMissing` | An `update`, `upsert` or `delete` file without the match column |
| 403 | `FORBIDDEN` | The caller lacks `BULK_RECORD_JOBS`, or the operation's object grant on the collection |
| 409 | `BULK_JOB_LIMIT` (`meta.limit`, `meta.scope` `tenant` or `user`) | `bulk.max-active-jobs` or `bulk.max-active-jobs-per-user` jobs are `QUEUED` or `RUNNING` |
| 413 | `PAYLOAD_TOO_LARGE` | The body is over the route's cap derived from `bulk.max-file-bytes`, before it is read |
| 422 | `BULK_FILE_TOO_LARGE` (`meta.limit`) | The decoded file is over `bulk.max-file-bytes` |
| 422 | `BULK_TOO_MANY_ROWS` (`meta.limit`) | More data rows than `bulk.max-rows` |
| 503 | `BULK_BUSY` (`Retry-After: 2`) | `bulk.max-concurrent-creates` creates already parse a file in this process |

Cancel and delete (C14):

| Status | Code | When |
|---|---|---|
| 400 | `enum` | A `status` other than `CANCELLED` |
| 409 | `BULK_JOB_FINAL` | A cancel of a `COMPLETED`, `FAILED` or `CANCELLED` job |
| 409 | `BULK_JOB_ACTIVE` | A `DELETE` of a `QUEUED` or `RUNNING` job |
| 503 | `DATABASE_BUSY` (`Retry-After: 1`) | A cancel that waited `bulk.cancel-lock-timeout-ms` for the running batch's row lock; nothing changed |

The results route (`GET /{slug}/api/bulk-jobs/{id}/results`, C12) answers `403 FORBIDDEN` without
`BULK_RECORD_JOBS`, `404 NOT_FOUND` for a job the caller cannot read, and `406 NOT_ACCEPTABLE` to an
`Accept` that admits neither `application/vnd.api+json` nor `text/csv`.

**Row and job codes** are attribute values, not HTTP errors (kn-protocol `errors.yaml` has no
section for them). A failed row's `bulk-job-results.errors[].code` is the code the record API would
answer for that write (`reference`, `type`, `UNIQUE_VIOLATION`, `NOT_FOUND`, …) or one of:

| Code | When |
|---|---|
| `MATCH_AMBIGUOUS` | The match field found more than one record (it lost its uniqueness mid-job) |
| `MATCH_EMPTY` | The row's match cell is empty (except `upsert` by `id`, which inserts) |

A `FAILED` job's `errorCode`:

| Code | When |
|---|---|
| `ACTOR_UNAVAILABLE` | At a batch's start the owner is not `ACTIVE`, lost `API_ACCESS` or `BULK_RECORD_JOBS`, or the tenant is not routable (C2) |
| `CREDENTIAL_REVOKED` | The PAT or connected-app token that created the job is no longer live (C2) |
| `COLLECTION_GONE` | The collection was deleted, or recreated under the same name with another id (C9) |
| `TIMEOUT` | The queue gave up after the last attempt timed out (`bulk.batch-timeout-seconds`, C11) |
| `EXHAUSTED` | The queue gave up after the last attempt was busy (C11) |
| `ABANDONED` | A replica lost the lease, or the retention job found no live queue job for twice `bulk.batch-timeout-seconds` (C11, C15) |

## Documents (kn-dev spec p6/12, `crates/kn-core/src/documents.rs`, `docs/documents.md`)

Generate (`POST /{slug}/api/documents`) answers in the spec's step order, the first failure
answering and nothing written. A generation error's `meta.pointer` points at the template node,
relative to the item (`/body/0/content/1`), never at a field's name. Every answer is `no-store`.

| Status | Code | When |
|---|---|---|
| 400 | field code at the member's pointer | A missing or ill-typed body member; an `idempotencyKey` off `^[A-Za-z0-9_.:-]{1,200}$` |
| 403 | `FORBIDDEN` | Not a user (a service principal, a connected app's machine token), or no `GENERATE_DOCUMENTS` |
| 404 | `NOT_FOUND` | The record does not exist or the generator cannot read it; a replayed key's document fails C24 |
| 409 | `IDEMPOTENCY_KEY_REUSED` | The generator's key names a document of another template or record |
| 422 | `DOCUMENT_TEMPLATE_UNAVAILABLE` (`/data/attributes/template`) | No active template of that key for that collection whose permission the generator holds: one answer for all four |
| 422 | `DOCUMENT_TEMPLATE_STALE` (`meta.pointer`) | A path names a field that no longer exists, became unmergeable or became encrypted |
| 422 | `DOCUMENT_FIELD_HIDDEN` (`meta.pointer`) | A field used, or a collection on a path, the generator cannot read |
| 422 | `DOCUMENT_RECORD_HIDDEN` (`meta.pointer`) | A set to-one linkage whose target the generator cannot read |
| 422 | `DOCUMENT_DATA_TOO_LARGE` (`meta.limit`, `meta.reason` `rows`, `resources`, `records`, `bytes`) | The snapshot is over a `documents.*` read limit |
| 422 | `DOCUMENT_TOO_LARGE` (`meta.reason` `input`, `pages`, `bytes`, `output`; `meta.limit`) | The render request, the pages, the PDF or the output is over its limit |
| 422 | `DOCUMENT_RENDER_LIMIT` (`meta.reason` `fuel`, `memory`, `deadline`, `stack`) | The sandbox ended the render |
| 422 | `DOCUMENT_RENDER_FAILED` (`meta.reason` `layout`, `font`, `image`, `trap`; `meta.pointer` when known) | The renderer failed; no text from it reaches the answer |
| 422 | `DOCUMENTS_STORAGE_FULL` (`meta.limit`) | The tenant's stored bytes plus this document are over `documents.max-tenant-bytes` |
| 429 | `DOCUMENT_RATE_LIMITED` (`Retry-After`) | A user, tenant or flow hourly rate is spent |
| 503 | `DOCUMENT_RENDER_BUSY` (`Retry-After: 1`) | The renderer is not compiled yet, or no render slot or memory within `documents.render.slot-wait-ms`; no rate spent |
| 504 | `DOCUMENT_GENERATION_TIMEOUT` | The deadline passed before the commit; nothing stored |

The reads (`GET …/documents`, `…/{id}`, `…/file`, `…/pages/{n}`) and `DELETE …/{id}` answer
`404 NOT_FOUND` for a document that does not exist, belongs to another tenant or fails C24; the
list answers `400` at a missing `filter[collection]` or `filter[record]` and `404` for a record the
caller cannot read. `…/file` answers `406 NOT_ACCEPTABLE` to an `Accept` that does not admit
`application/pdf`. `DELETE` answers `403 FORBIDDEN` without `DELETE_DOCUMENTS` or update of the
record; `PATCH` answers `403 DOCUMENT_IMMUTABLE`.

`GET /{slug}/api/document-template-options` answers `403 FORBIDDEN` without `GENERATE_DOCUMENTS`
and `400` at a missing `filter[collection]`; a collection the caller cannot read is an empty list,
not an error. `POST /{slug}/api/document-previews` answers `403 FORBIDDEN` without
`CUSTOMIZE_APPLICATION`, `400` for a body with neither or both of `template` and `definition`, a
`pages` list over `documents.preview.max-pages` or a `dpi` off 48–200, and `400` at
`/data/attributes/definition/…` when an unsaved definition fails the template save validator. Past
that it answers Generate's codes for the same step (`422 DOCUMENT_TEMPLATE_UNAVAILABLE` for an
unknown saved key, the C10 read refusals, the size and render failures), `503
DOCUMENT_RENDER_BUSY` when a newer preview of the same user replaces it, and `504
DOCUMENT_GENERATION_TIMEOUT` past the deadline. A preview stores nothing and spends no rate.

## Message templates (kn-dev spec p8/45, `crates/core-metadata/src/message_templates/`)

A save and a preview answer the same `400` codes, one error per problem; a preview's pointers start
at `/data/attributes/template`.

| Code | Pointer | When |
|---|---|---|
| `messageSourceRequired` | `body` | Both or neither of `body` and `html` |
| `messageTextDerived` | `text` | A `text` beside a `body`: the plain part is made from the blocks |
| `messageLinkInvalid` | the node's `href` or `src` | Not a literal `https:` (or, in a link, `mailto:`) address nor a declared variable that is one text |
| `messageBodyTooComplex` | the node over the limit | More than 500 nodes or 8 levels (`meta.reason`, `meta.limit`) |
| `undeclaredVariable` | the node's `name`, `when/variable` or `text/variable`; a written source | A name that is no declared text, number or boolean, nor one of the reserved `tenant.*` and `recipient.email` |
| `type` | `…/when/equals` | The value compared with is not of the variable's type |
| `templateSyntax`, `secretVariable`, `maxBytes` | the source, `body` for what a body makes | As for a written source |

Every other fault of a body is its JSON Schema keyword (`oneOf`, `required`, `maxLength`, …) at the
node. `POST /{slug}/api/message-template-previews` answers `403 FORBIDDEN` without
`CUSTOMIZE_APPLICATION`, `400 INVALID_PAYLOAD` for a member it does not know, `400` at
`/data/attributes/values/…` for a value that does not fit its variable, and `422
TEMPLATE_RENDER_FAILED` with `meta.part` when a part does not render with these values, as the send
would fail. No error carries a value or a piece of source.

## Form documents (kn-dev spec p6/17, `crates/kn-core/src/form_documents.rs`, `docs/documents.md`)

No answer names a protected value, and causes a caller must not learn share one answer. Every answer is `no-store`.

| Status | Code | When |
|---|---|---|
| 400 | `formAnswerNotAllowed`, `formAnswerInvalid` (at the answer) | An unknown or locked field; a value of the wrong type or over its limits |
| 403 | `SIGNATURE_NOT_ALLOWED` | A review or signature by a PAT, a delegate, an impersonation, a service principal or an app without `signsDocuments` |
| 404 | `NOT_FOUND` | The form does not exist, or the caller neither signs it nor may read its status |
| 409 | `FORM_DOCUMENT_OPEN` (`meta.formDocument`) | This template, record and signer already have an open form |
| 409 | `FORM_DOCUMENT_SIGNED` | An answer, a review or a delete of a signed form |
| 409 | `FORM_SIGNER_CHANGED` | The signer path now reaches another user |
| 409 | `FORM_REVIEW_ENDED` | A wrong, used or expired challenge, an ended review, another digest: one answer for all |
| 409 | `DOCUMENT_KEPT` (`meta.keepUntil`) | A delete of a kept document, its record or its collection |
| 412, 428 | `PRECONDITION_FAILED`, `PRECONDITION_REQUIRED` | An answer with a stale `If-Match`, or without one |
| 422 | `FORM_TEMPLATE_UNAVAILABLE` | No active template the caller may use, or outside its window: one answer for all |
| 422 | `FORM_SIGNER_UNAVAILABLE` | The signer path reaches no active user |
| 422 | `FORM_SIGNER_CANNOT_READ` (`meta.field`) | The signer cannot read a locked field's prefill |
| 422 | `FORM_INCOMPLETE` (`meta.field`, `meta.reason`, a rule's `meta.rule`) | A review with problems, one error per problem; a rule's `detail` is its message |
| 422 | `FORM_WRITE_REFUSED` | A record of the signature was refused; the cause is only in the audit event `form-document.write-refused` |
| 503 | `DOCUMENT_KEY_UNAVAILABLE` (`Retry-After`) | The tenant's `documents` key is revoked, destroyed or unreachable |

A review and a signature also answer Generate's `DOCUMENT_RENDER_BUSY`, `DOCUMENT_RATE_LIMITED`, `DOCUMENT_GENERATION_TIMEOUT` and
`DOCUMENTS_STORAGE_FULL`. A template save answers the `form…` field codes of `core_documents::forms`, each at its member.

A designed form (kn-dev spec p6/18, part B) adds, on a save and under `definition/` on a preview:

| Field code | `meta.reason` | When |
|---|---|---|
| `formSourceRequired` | | Both `source` and `layout`, or neither |
| `formLayoutInvalid` | `notPlaced` | A field, an option, the statement or the signature has no box; at that member |
| | `placedTwice`, `unknownField`, `unknownOption`, `wrongKind`, `repeated`, `combNeedsLength`, `overlaps` | At the node |
| | `placeNotAllowed` | A `place` or `pdfField` in an item with a layout |
| `formLayoutOverflow` | `cell`, `margin`, `page` | What is drawn leaves its cell, its margin or its page; at the node |
| `formLayoutGlyphs` (`meta.count`) | | Characters the fonts cannot draw |
| `formLayoutNotDrawable` | `limit`, `image`, `layout` | The renderer gave up, at the node when it names one |
| `formSourceTooLarge` | `pages`, `bytes` | The laid-out form is over `documents.forms.*` |
| `formPlaceInvalid` | `missing` | An uploaded form's field, option or signature without a place |

## Operation plans (kn-dev spec p8/06, `crates/kn-core/src/operation_plans.rs`)

| Status | Code | When |
|---|---|---|
| 403 | `OPERATION_NEEDS_APPROVAL` | A delegated request to a plan-tier route (`meta.operation`), or a delegated create, update or delete of a collection tagged `agent.write: plan` (`meta.collection`, and `meta.operation` when the write is plannable). Answered before the handler; the `expose: config` routes keep p5/15's rules (R8) |
| 422 | `OPERATION_NOT_PLANNABLE` | `POST /{slug}/api/operation-plans` names an operation that is not plan-tier in kn-protocol's `agent-tools.json`, or a records write of a collection that is not a plan collection (R9) |
| 422 | `CROSS_TENANT_PLAN` | A draft names another tenant: a tenant parameter (`slug`) at `/data/attributes/parameters/<name>`, or a body `tenantId` (R9) |
| 400 | `INVALID_PAYLOAD` | A draft's member, parameter or body against the operation's schema (pointer under `/data/attributes/…`; the body over `operations.plans.max-body-bytes` with `meta.limit`); a missing or extra `basis` (`/data/attributes/basis`) |
| 429 | `TOO_MANY_PENDING_PLANS` | The caller already has `operations.plans.max-pending` pending plans (`meta.limit`) |
| 409 | `PLAN_MISMATCH` | A request carrying `Kn-Operation-Plan` that the plan does not match; nothing runs. `meta.reason`: `state` (unknown id, or not `pending`), `session` (not an `oidc` session), `actor` (another person), `operation` (another route), `digest` (another request) (R12) |
| 409 | `CONFLICT` | A withdraw of a plan that is not `pending` (`meta.state`); an outcome for a plan that is not `reserved` |
| 404 | `NOT_FOUND` | A plan outside the caller's visibility: a delegated caller or a session without `VIEW_SETUP` sees only its own user's plans (R10) |

A failed operation leaves its plan `failed` with the status and up to 20 error codes; core
reserves the plan before the handler and records the outcome after it (D10).


## Node administration (kn-dev spec p9/07, `crates/core-authz/src/node_admin.rs`)

| Status | Code | When |
|---|---|---|
| `403` | `ORG_NODE_NOT_BELOW` | a node admin's write names its binding node or a node not strictly below it (`source.pointer` `/data/id` or the `orgNode` relationship) |
| `403` | `PROFILE_NOT_ASSIGNABLE` | a granted profile outside the node admin's ceiling, at `/data/relationships/profile`; `meta.reason` `not-listed`, `exceeds-permissions` (`meta.permissions`) or `exceeds-ceiling` (`meta.profiles`) |
| `403` | `USER_NOT_OWNED` | an account change of a user with a live assignment outside the binding's subtree, a service user or a platform admin |
| `403` | `NODE_ADMIN_SELF` | a node admin's change of itself or of its own assignment |
| `403` | `FORBIDDEN` | `meta.reason: delegated` on a `subtree-admin` operation (R31); `meta.reason: nodeAdmin` for a member a node admin may not change |
| `429` | `INVITATION_LIMIT_EXCEEDED` | more invitations in the last hour than `org-tree.invitations.max-per-hour`, with `Retry-After` |
| `400` | `orgNodeNotInReach` | a field error: a parent or invited node out of the binding's reach |

## Node lifecycle (kn-dev spec p9/12, `crates/kn-core/src/org_lifecycle/`)

| Status | Code | When |
|---|---|---|
| `409` | `ORG_NODE_OFFBOARDING` | a write at, into or out of a frozen subtree (R25–R27): a record create, update, move or delete at a frozen node (`/data/relationships/orgNode`), a reference into it (`/data/relationships/<field>`), a node status write (`/data/attributes/status`); a start at a node whose node, ancestor or descendant is offboarding. `meta.offboarding`. The trigger `kn_org_node_frozen` raises SQLSTATE `KN409`, which kn-db maps to the same answer |
| `409` | `ORG_NODE_NOT_SUSPENDED` | an offboarding of a node that is not `SUSPENDED` (`meta.status`) |
| `409` | `ORG_NODE_ROOT` | an offboarding of the root |
| `409` | `ORG_NODE_PURGE_BLOCKED` | a confirm or resume while something outside the subtree still references it, or a domain is bound in it (`meta.blockers`: `reference`, `domain` with `id`) |
| `409` | `EXPORT_INCOMPLETE` | a confirm of an export whose manifest is not complete (`meta.gaps`: the contents whose `rows` differ from `stored` or that hide fields) |
| `409` | `INVALID_STATUS_TRANSITION` | a transition R57 does not list (a restart from `CANCELLED`; an early erase before `PURGED`) |
| `403` | `OFFBOARDING_NEEDS_SESSION` | fetching the export, confirming, resuming or erasing with a PAT or a delegated token (R58) |
| `403` | `FORBIDDEN` | `meta.reason: requester` for a confirm, resume or retry by anyone but the requester |
| `403` | `ORG_NODE_NOT_ENFORCED` | a node admin's template write or offboarding (the routes are `root-only`) |
| `400` | `exportNotConfirmed` | a field error: `confirmExportSha256` is not the manifest's digest |
| `400` | `rootTypeReserved`, `settingNotNodeScoped`, `seedCollectionNotNodeScoped`, `seedReference`, `seedCycle` | field errors of a template save (R1–R5) |
| `400` | `adminProfileMissing` | a provision names `admin` but the template has no `adminProfile` |
| — | `EXPORT_BUSY`, `EXPORT_TOO_LARGE`, `EXPORT_ERROR`, `ORG_CONTEXT_ENDED`, `UNCONFIRMED` | an offboarding's `errorCode` (R30, R34, R37) |

A provision's error from a template part carries `meta.template.member` (e.g. `/seed/1`) beside
the pipeline's `source.pointer`. The flow tools answer `OrgNode.Forbidden`, `NotFound`,
`Conflict`, `Invalid` and `Busy` (`docs/flows.md` → Org node tools).

## Calculation runs (kn-dev spec p10/06, `crates/kn-core/src/calculations/`)

| Status | Code | Meaning |
|---|---|---|
| 409 | `CALCULATION_RUN_ACTIVE` | A version of the key is live, or a purge of a run that is not final. |
| 409 | `CALCULATION_RUN_CLOSED` | The run is closed: it cannot be cancelled, closed again or purged. |
| 409 | `CALCULATION_RUN_FINAL` | The run has already ended (failed). |
| 409 | `CALCULATION_RUN_NOT_COMPLETE` | A close of a run not `CALCULATED`, with a pending subject or an unmet failure policy; a VERIFY of a run that is not `CALCULATED` or `CLOSED`. |
| 409 | `CALCULATION_ENGINE_UNAVAILABLE` | No engine with the digest the verified run recorded. |
| 409 | `CALCULATION_INPUTS_PURGED` | A VERIFY needs inputs retention deleted (`calc.inputs.keep-days-after-close`). |

A run's own `errorCode` (on `calculation-runs`): `OUTPUT_INVALID`, `FUNCTION_FAILED`, `NON_DETERMINISTIC` (a VERIFY found a difference), `ENGINE_UNAVAILABLE`, `OWNER_NOT_PERMITTED`, `PIN_UNREADABLE`, `MAX_SUBJECTS`, `INPUT_TOO_LARGE`, `KIND_GONE`, `INPUTS_PURGED`, `HASH_DIFFERS` (a subject of a VERIFY), `QUOTA_EXCEEDED`. The flow tools raise `Calculation.Invalid`, `Calculation.Forbidden`, `Calculation.NotFound`, `Calculation.Conflict`.

## Data snapshots (kn-dev spec p10/07, `crates/kn-core/src/data_snapshots.rs`, `data_snapshots/`)

| Status | Code | When |
|---|---|---|
| `422` | `SNAPSHOT_ITEM_HIDDEN` | a record named by id, or a setting, that the capturer cannot read (`meta.item`; the cause is never given beyond "not readable") |
| `422` | `SNAPSHOT_TOO_LARGE` | a capture past `snapshots.max-items` or `snapshots.max-bytes` (`meta.limit`); nothing is written |
| `422` | `SNAPSHOT_STORAGE_FULL` | the tenant's snapshot bytes plus this one are over `snapshots.max-bytes-per-tenant` |
| `403` | `SNAPSHOT_CONTENT_WITHHELD` | an item or items page where any part of the content is not readable by the caller now (R17) |
| `403` | `FORBIDDEN` | `PATCH` of a snapshot (it never changes), or a delete before `snapshots.min-age-before-delete-days` |
| `409` | `IN_USE` | a delete of a snapshot a record's `LOOKUP` field references (R21) |
| `400` | `snapshotSpec` | a snapshot-spec save rule (field code, at the member's pointer) |
| `504` | `REQUEST_TIMEOUT` | a capture past `snapshots.capture-deadline-ms` |

The flow tools raise `Snapshot.Hidden`, `Snapshot.TooLarge`, `Snapshot.Invalid` and `Record.Forbidden`.

## Calendars (kn-dev spec p10/20, `crates/core-calendars/`, `crates/core-api/src/calendars.rs`)

| Status | Code | When |
|---|---|---|
| `409` | `CALENDAR_CYCLE` | a calendar's `parent` would close a loop (`meta.calendar`); the parent writes are serialized by a tenant advisory lock taken before the row's own lock |
| `422` | `CALENDAR_NOT_DEFINED` | no rule of the calendar's chain covers a date (`meta.calendar`, `meta.date`); a scheduled job on that calendar fails its slot with the same `errorCode` |
| `422` | `CALENDAR_NO_WORKING_DAY` | a search found no working day within `calendar.max-shift-days` (`meta.calendar`, `meta.date`) |
| `400` | `calendarNotSpecified` | no `calendar` and no `calendar.default` at the caller's node |
| `400` | `calendarRangeTooLarge` | a walk past `calendar.max-range-days` (`meta.limit`) |
| `400` | `calendarRequired` | a scheduled job with `onNonWorkingDay` other than `run` and no `calendar` |
| `400` | `calendarDepth` | a parent chain longer than `calendar.max-depth` |
| `400` | `anchorInvalid` | a period schedule or cutoff anchor its pattern cannot generate |
| `400` | `reference`, `notApplicable`, `required`, `timeZoneUnknown` | an unknown calendar, schedule or rule; an attribute the operation does not use; a missing one; an unknown IANA zone |

The flow tools raise `Calendar.NotDefined`, `Calendar.NoWorkingDay`, `Calendar.RangeTooLarge` and `Calendar.Unknown`.

## Record page work surface (kn-dev spec p8/23, `crates/core-metadata/src/related_lists.rs`, `record_actions.rs`)

| Status | Code | When |
|---|---|---|
| `400` | `relatedListFieldUnknown` | a `collections.relatedLists` entry names a collection or field that does not exist or is not a user collection's field, at `/data/attributes/relatedLists/<i>/collection` or `/field` |
| `400` | `relatedListTargetMismatch` | the entry's field is not an active reference field that targets this collection |
| `400` | `relatedListDuplicate` | the same collection and field twice, at `/data/attributes/relatedLists/<i>` |
| `400` | `relatedListColumnUnknown` | a `columns` member or `sortField` that is no active field of the child, at `/data/attributes/relatedLists/<i>/columns/<j>` or `/sortField` |
| `400` | `relatedListOnCreateInvalid` | an entry has `onCreate: true` without `edit.create: true`, at `/data/attributes/relatedLists/<i>/onCreate` (kn-dev spec p8/32 R4) |
| `400` | `keyFieldInvalid` | a `keyFields` name that is unknown, inactive, of a long type, protected or repeated, at `/data/attributes/keyFields/<i>` |
| `400` | `recordActionFieldUnknown` | a `ui-record-actions` row whose `$record` token, `update.set` name or `create-related` child field is no field of its collection (an audit field cannot be set), at the member's pointer under `/data/attributes/config` |
| `400` | `relatedListWhenInvalid` | a `relatedLists` entry's `visibleWhen` does not compile as a BOOLEAN formula over this collection's fields or reads a protected field, at `/data/attributes/relatedLists/<i>/visibleWhen` (`meta.diagnostics`, spec p8/24 R19) |
| `400` | `recordActionWhenInvalid` | a `visibleWhen` that does not compile as a BOOLEAN formula over the collection's fields, at `/data/attributes/visibleWhen` (`meta.diagnostics`) |

## Record notes and tasks (kn-dev spec p8/25, `crates/core-metadata/src/record_entry_rules.rs`, `crates/core-authz/src/record_entries.rs`, `crates/core-api/src/assigned.rs`)

| Status | Code | When |
|---|---|---|
| `400` | `entryFieldNotForType` | a member that does not belong to the entry's type (a task's `status` or `dueDate` on a note, a note's `body` on a task), at the member's pointer; an empty note body is `VALIDATION_FAILED` at `/data/attributes/body` |
| `409` | `ENTRY_TYPE_NOT_ENABLED` | the record's collection does not list the type in its `composer` (R9); turning a type off keeps the entries and reads |
| `422` | `ENTRY_TOO_LARGE` | a body whose canonical form is over `entries.max-body-bytes` (R4) |
| `422` | `ENTRY_LIMIT_REACHED` | the record holds `entries.max-per-record` entries (R7, counted under an advisory lock); the tenant's `quota.record-entries` is the generic `QUOTA_EXCEEDED` |
| `404` | `NOT_FOUND` | the record is unreadable to the caller, or the collection is a system collection (R3), or `GET /api/record-entries/{id}` (R8: only the two list shapes are served) |
| `400` / `403` | | any other list of `record-entries`; `403` to read another user's tasks (R17) |

A create or an assignee-changing `PATCH` answers `data.meta.assigneeCanRead: false` when the assignee cannot read the record (Q9); the core shows the notice. Reads and writes are decided by the parent record (`record_entries::judge`): there is no object grant on `record-entries`; `MANAGE_RECORD_ENTRIES` lets a holder edit, complete and delete any entry on a record they may read.

## Decision tables (kn-dev spec p10/05, `crates/core-decisions/`, `crates/core-metadata/src/decisions.rs`)

| Status | Code | When |
|---|---|---|
| `422` | `DECISION_TEST_FAILED` | a save, config plan step or git apply of a `decision-tables` item with a failing embedded test: one error per test at `/data/attributes/tests/<i>`, `meta.test`, `meta.expected`, `meta.actual`; nothing is stored |
| `422` | `DECISION_INPUT_INVALID` | an evaluation with a wrong-typed, unknown or missing input (`meta.input`; the value is never echoed) |
| `400` | `FORMULA_INVALID` | a row's `when` or `then` that does not compile as a pure formula over the inputs, at `/data/attributes/rows/<i>/when` |
| `400` | `decisionOverlap` | two rows of a `unique` table with the same condition |
| `500` | `LOOKUP_AMBIGUOUS` | a lookup read two rows for one key and day: a defect, never answered with a guess |

The flow tool raises `Decision.InputInvalid`, `Decision.NoMatch`, `Decision.Ambiguous` and `Decision.Limit`. The formula diagnostics `LOOKUP_*`, `DECIDE_*` and `DECISION_*` are listed in `kn-protocol/schemas/metadata/formula-diagnostic.v1.schema.json`.

## Lookups (kn-dev spec p10/05 R1-R16)

Compile diagnostics (`FORMULA_INVALID`, `meta.diagnostics[].code`): `LOOKUP_LITERAL`, `LOOKUP_TABLE_SCOPE`,
`LOOKUP_KEY_MISMATCH`, `LOOKUP_NO_UNIQUE_KEY`, `LOOKUP_FIELD_TYPE`, `LOOKUP_ASOF_TYPE`, `LOOKUP_KEY_TYPE`,
`LOOKUP_LIMIT`, `LOOKUP_NESTED`, `LOOKUP_UNAVAILABLE`, `DECIDE_*`, `CALENDAR_UNAVAILABLE` (a calendar function outside a validation rule or seal condition), `CALENDAR_UNKNOWN`, `CALENDAR_NOT_DEFINED`, `CALENDAR_ARGUMENT`, `CALENDAR_LIMIT`. Evaluation errors (null plus
`meta.formulaErrors[field]`, no key value in a message): `LOOKUP_NOT_FOUND` (`LOOKUPREQUIRED` only),
`LOOKUP_AMBIGUOUS`, `LOOKUP_TIMEOUT`, `LOOKUP_LIMIT`, `DECISION_NO_MATCH`, `DECISION_AMBIGUOUS`,
`DECISION_LIMIT`, `DECISION_INPUT_INVALID`. `409 IN_USE`: a delete of a collection, field or decision
table a formula or derivation names (`meta.dependants`), a rename of a field one names as result or key, and
a `rangeKeys` change that leaves a dated lookup without its key set (R12; collection and field names are also
immutable). Also a save diagnostic, from core-authz `lookup_reads` (R11): `LOOKUP_NOT_READABLE` in a
`400 FORMULA_INVALID` of a `fields` or `validation-rules` write whose user author cannot read the table or
the result field (platform writers and packages are trusted).

## Relationship reach (kn-dev spec p10/10)

| Status | Code | Meaning |
|---|---|---|
| 400 | `nodeAlreadyReached` | An `org-assignment-nodes` row whose node is the assignment's own or inside its subtree |
| 400 | `reachSubjectMismatch` | A `{reach, subject}` approver entry whose subject field does not target the relation's subject target |
| 400 | `reachRelationScope` | A `reach-relations` collection that is not `treeScope: tenant` |
| 400 | `definedKeyUnknown` | A defined-values key the set does not define or does not apply (p10/11) |
| 400 | `definedNoSet` | No published set resolves for a record's selector and date |
| 400 | `definedSetMismatch` | A `set` pin other than the server's |
| 400 | `definedValuesTooLarge` | `values` over `defined-fields.max-value-bytes` |
| 400 | `definedItemType` | A field-definition item of a type an item cannot take |
| 404 | `definedNoSet` | `GET /api/<collection>/_defined-fields/<field>`: no published set resolves (also `meta.code`) |
| 409 | `IN_USE` | Delete of a set a record pins (`meta.dependants`: `{type, key, path: "/<f>/set"}`), or of a `DEFINED_VALUES` field any set uses |
| 409 | `definedSetEmpty` | Publish of a set with no item |
| 409 | `definedKeyTypeConflict` | Publish with an item whose type differs from the field's declared filter key |
| 409 | `REACH_TOO_WIDE` | A relation resolved more than `reach.resolve.max-rows` rows; `meta.relation`, `meta.max` |

## Selection jobs and export (kn-dev spec p8/26)

- `POST /api/bulk-jobs` with `{action, source}`: `400 bulkSourceOrFile` (a source beside a file, `operation`, `collection`, `matchField` or `delimiter`, or a missing half), `400 bulkSourceEmpty` (no ids, or a query that matches nothing), `403 FORBIDDEN` (no `RUN_BULK_ACTIONS`, no update on the collection, a flow the caller may not launch), `400 reference` (an unknown or not-selection action), `422 BULK_TOO_MANY_ROWS` (`meta.limit` = `list.selection.max`, `meta.count`).
- A selection row that changed since create fails alone with `STALE_WRITE`; one the caller cannot read or write fails as the record entry answers. A launched run is the result's `runId`, action `launched`.
- `GET /{slug}/api/{collection}/_export`: `403 FORBIDDEN` (no `EXPORT_RECORDS` or read), `400 INVALID_QUERY` at `exportColumns` (unknown, hidden or secret), `406 NOT_ACCEPTABLE`, `422 DATA_EXPORT_TOO_LARGE` (`meta.count`, `meta.limit` = `data-export.max-rows`) before any byte. A page that fails mid-stream, or the deadline, cuts the connection.

## Reports (kn-dev spec p11/01, `crates/kn-core/src/reports.rs`)

- `POST /api/report-checks` answers `201` for a broken definition too: `valid: false` and the problems.
  Their codes are the closed list in kn-protocol's `schemas/reporting/report-problems.json`, not error
  codes. Only a broken envelope is `400`.
- `POST /api/report-previews`: `422 REPORT_INVALID`, one error per problem of severity `error`, its
  pointer under `/data/attributes/definition`, the problem's own code in `meta.problem` and its hint in
  `meta.hint`;
  `400 REPORT_PARAMETER_REQUIRED` at `/data/attributes/parameters/<key>`; `429 REPORT_BUSY` with
  `Retry-After` when `reports.concurrency.*` is full past its wait.
- A dataset that is `refused`, `noAccess`, `tooLarge` or `timedOut` is not an error: the answer is
  `201` and the other datasets stand.
- Both: `403 FORBIDDEN` without `CREATE_REPORTS`, `401` for a guest.

### Saved reports (kn-dev spec p11/02, `crates/kn-core/src/reports/`)

- Saving: `422 REPORT_INVALID` as a preview answers it; `400 immutable` for a body that names the owner;
  `409 REPORT_USES_HIDDEN_FIELDS` for an editor who sends `definition` and may not see all of the stored
  one, with no detail; a name taken is the collection's `409 UNIQUE_VIOLATION`. Warnings are `meta.warnings`.
- `POST /api/report-shares`: `400 reportShareGrantee` (not exactly one of `user`, `profile`, `orgNode`,
  `includeBelow` without a node, or one the caller cannot name), `400 reportShareEveryone` (the root
  node), `409 REPORT_IS_WORKSPACE`, `409 UNIQUE_VIOLATION` (already shared with them), `409
  QUOTA_EXCEEDED` past `reports.max-shares`.
- `POST /api/report-transfers`: `404` for someone who can neither open the report nor manage reports,
  `403` for one who can open it and not give it away, `403 ORG_NODE_READ_ONLY` below the root,
  `400 reportShareGrantee` (a new owner who is not active, internal and a holder of `CREATE_REPORTS`, or
  who is the owner), `409 REPORT_IS_WORKSPACE`, `409 REPORT_IS_PACKAGED`, `409 REPORT_NAME_TAKEN` with a
  free one in `meta.suggestion`.
- `POST /api/report-runs`: `404` for a report the caller cannot open; the parameters' errors of a
  preview; `422 REPORT_INVALID` with no detail when the saved definition no longer passes the check;
  `429 REPORT_BUSY`, live as a preview and `mode: background` past `reports.background.max-per-user`;
  `403` for a delegated caller's `mode: background`.
- `PATCH /api/report-runs/{id}`: `409 REPORT_RUN_ENDED`. `GET …/{id}/result`: `409 REPORT_RUN_NOT_ENDED`,
  `409 REPORT_RESULT_OUTDATED` (the caller's access, their node, the tree below it or the report
  changed), `404` when there is none, it is no longer kept, or the report can no longer be opened.
- `POST /api/report-drills`: `400 reportCell` for a row, column or value the data set does not have.
- `GET /api/report-grantees`: `400` below two characters, `429 RATE_LIMIT_EXCEEDED` past
  `reports.grantees.max-per-minute`.

### Ask, summaries and what changed (kn-dev spec p11/03, `crates/kn-core/src/reports/`)

- `POST /api/report-drafts`: `409 REPORT_AI_OFF` (a switch is off or no model is chosen; `GET
  /api/report-options` names what is missing to who may set it), `409 REPORT_USES_HIDDEN_FIELDS` for a
  report to change whose definition the caller may not see all of, `429 REPORT_AI_LIMIT` with
  `Retry-After` past `reports.ai.max-requests-per-user-per-hour`, `403` without `CREATE_REPORTS` and for
  an assistant, an app or staff acting as the person.
- A question that fails is not an error: the draft ends `failed` with `reason` `AI_OFF`,
  `MODEL_UNAVAILABLE`, `LIMIT_REACHED`, `NOT_UNDERSTOOD` or `TIMED_OUT`.
- `GET /api/report-drafts/{id}` and `GET /api/report-summaries/{id}`: `404` for another person's or one no
  longer kept, `409 REPORT_RESULT_OUTDATED` when what the caller may see changed since. `PATCH` of a draft
  that ended is `409 REPORT_RUN_ENDED`.
- `POST /api/report-runs` with `summary: true` never fails for the summary: past the limit, or when it
  could not begin, the run is answered without one.
- `POST /api/report-drivers`: `400 reportCell` for a row, column or value the dataset does not have; a
  calculated value and a missing period are `400`, with `meta.hint` for the first; `403` for `by` or
  `definition` without `CREATE_REPORTS`.

### Files (kn-dev spec p11/05, `crates/kn-core/src/reports/files.rs`, `paper.rs`)

- `POST /api/report-files`: `404` for a report the caller cannot open, `403` without `EXPORT_REPORTS` and for an
  assistant, an app or staff acting as the person, `403 REPORT_RECORDS_NOT_EXPORTABLE` when nothing but rows of
  records is in it, `400 reportDataset`, the parameters' errors of a preview, `429 REPORT_FILE_LIMIT` with
  `Retry-After`, `429 REPORT_BUSY` past `reports.background.max-per-user`, `409 REPORT_FILE_STORAGE_FULL`.
- A file that could not be made is not an error: it is `failed` with `problem {code, of, limit}`.
- `GET …/{id}` and `…/{id}/content`: `404` for another person's, a deleted one or one past its time,
  `409 REPORT_RESULT_OUTDATED` when what its person may see or export changed; `…/content` of one not made yet is
  `409 REPORT_RUN_NOT_ENDED`. `PATCH` of a failed one is `409 REPORT_RUN_ENDED`.
- `POST /api/report-paper-previews`: `403` without `CREATE_REPORTS`, `422 REPORT_INVALID` as a preview,
  `422 REPORT_FILE_TOO_LARGE`, `429 REPORT_BUSY`, `503 DOCUMENT_RENDER_BUSY`.

### Schedules, runs and copies (kn-dev spec p11/06, `crates/kn-core/src/reports/schedules/`)

- `/api/report-schedules` and the routes beside it are the owner's alone: anyone else's id is `404 NOT_FOUND`, an
  administrator's request included. Making, changing, testing and Send now need the person's own session, or the
  plan they approved (`403 FORBIDDEN`).
- Create and change: `403 FORBIDDEN` with `meta.permission` `SHARE_REPORTS` (naming others), `SEND_REPORT_COPIES`
  or `EXPORT_REPORTS` (a copy); `400 reportShareGrantee`, `reportShareEveryone` and `reportScheduleRecipient` at the
  recipient; `400 reportCopyDomain` at its `address`; `400 reportScheduleTooOften` at `cron`;
  `400 reportScheduleCondition` at the condition's member; `400 reportParameter`; `409 QUOTA_EXCEEDED`.
- `409 REPORT_RECIPIENT_CANNOT_OPEN` with `meta.recipients`, only to whoever keeps the report. Anyone else's schedule
  is saved, since the refusal would say whom the report is shared with.
- `409 REPORT_COPY_UNCONFIRMED`: a copy, or what it shows, is not what its owner confirmed.
- `409 REPORT_SCHEDULE_STOPPED`: an administrator stopped it, or Send now of a paused one.
- `429 REPORT_SCHEDULE_TOO_SOON` (Send now: the last run still goes, or was less than
  `reports.schedules.min-interval-minutes` ago, or the day's runs are used) and `429 REPORT_TEST_LIMIT`, both with
  `Retry-After`.
- kn-notify's own reads, `GET /internal/report-deliveries/…` and `POST /internal/report-schedule-stops`, answer `401`
  without the service token. A file that may not go any more is `404`, whatever the reason; a stop is always `204`.

### The builder and versions (kn-dev spec p11/04, `crates/kn-core/src/reports/versions.rs`)

- `POST /api/report-checks` with `forBuilder: true` adds `reading`, `blocks`, `stops` and each problem's
  `fixes`; a value that is no boolean is `400` at `/data/attributes/forBuilder`.
- `GET /api/report-sources`: `403 FORBIDDEN` without `CREATE_REPORTS`.
- `GET /api/report-versions` without `filter[report]`, or with another parameter: `400 INVALID_QUERY` with
  the parameter as its source. `404` for a report whose versions the caller does not read: only the owner
  does, or for a workspace report a holder of `PUBLISH_REPORTS` at the root. `403` for an assistant, an
  app or staff acting as the person.
- `GET /api/report-versions/{id}`: `404 NOT_FOUND`, the same words for a version that is another's, that is
  no longer kept and that never was.
