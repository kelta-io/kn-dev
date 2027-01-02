# Config types

Spec: kn-dev `specs/p2/08-config-schemas-graph.md`. Contracts: kn-protocol
`schemas/config/` (the meta-schema `config-type-schema.v1`, `config-graph.v1`, the canonical
vectors, the published `types/<type>.v1.schema.json`) and `openapi/core/config.yaml`.

## What a config type is

A system collection with `kind: config` and `tenancy: tenant` is a config type
(`core_metadata::config::ConfigTypes`). Every one gets a generated JSON Schema
(`core_metadata::schema::config_type_schema`), a node per row in the tenant's config graph, and
the reference guards. The read-only `components` catalog is also a config type (p2/09); route targets reference it
by key, and its package rows stay outside tenant exports. JSON field schemas may name a
JSON-pointer fragment of an embedded contract, such as `component.v1#/properties/placements`.
The published config schema embeds the full resource, including definitions needed by that fragment.

Adding one needs no code here: declare its references (below), run
`KN_UPDATE_DOCS=1 cargo nextest run -p kn-core published_config_schemas_are_generated`, accept
the `core_metadata::schema` snapshot and commit kn-protocol's new
`schemas/config/types/<type>.v1.schema.json` (`kn-core/schemas` is a link to kn-protocol's
`schemas/`, kn-dev spec ops/monorepo D6, so the test writes it there). The test fails while a
generated schema differs from the committed file, so any change to a config type's schema (a
field, a description, an embedded kn-protocol schema) changes kn-protocol in the same PR. The acceptance suite
(`acceptance/metadata-contract/`) needs a builder for it.

## The item form

What a schema describes and the graph reads (`config::item_form`): the row without `id`,
`tenantId`, audit, `systemMaintained`, `derived` and `serverOnly` fields; nulls left out; a
by-id reference (`LOOKUP`, `MASTER_DETAIL`) as its target's natural key.

## Declaring references

- A field's `reference` becomes `x-kn-ref`: `LOOKUP` and `MASTER_DETAIL` store the target's id
  (`by: id`); a `STRING` field with a `reference` stores its natural key (`by: key`). `onDelete`
  is `cascade` for `MASTER_DETAIL`, else `restrict`, unless `reference.onDelete` says otherwise.
  `reference.resource` names a platform resource (`scope: platform`). `reference.within: "self"`:
  the value is the last part of the target's key, the referencing item the rest.
  `reference.credentialTypes` (spec p3/05 C12, only on a reference to `credentials` or
  `platform-credentials`) becomes the `x-kn-ref`'s `credentialTypes`: G1 refuses a target of
  another `credentialType` (`400 reference`); G2's `409 IN_USE` keeps the referenced credential.
- A property marked `x-kn-secret-binding: true` (a credential type's `propertiesSchema`) is the
  walker's `Annotation::SecretBinding`: a plan that changes its normalized value is
  `destructive` (spec p3/05 C7), since the write clears the secret.
- A `JSON` field with `schema` (the `$id` of a kn-protocol schema read under `schemas/` and
  embedded by `core_model::protocol`) carries that schema's `x-kn-ref`s: `ui-routes.target`
  (`ui-route-target.v1`: a redirect's `ref`), `collections.uniqueConstraints`, `collections.rangeKeys`
  (`unique-constraints.v1`: each `fields[]` name, `within: "self"`).
  `collections.ledger` (`ledger.v1`, kn-dev spec p10/04 R1) names its `account`, `amount`, `effectiveDate` and
  `dimensions` fields the same way (`within: "self"`, `onDelete: restrict`: `409 IN_USE` while the ledger names them);
  a config plan that sets it adds the six system fields and `DdlOp::CreateLedgerGuards` (append-only and balance
  triggers), and a plan that deletes a ledger collection is a destructive step.
  The walker also follows `x-kn-ref` under `propertyNames`: each object key is a reference value
  (kn-dev spec p8/09 R6: the field names of a metric's `filter`, `metric-definition.v1`).
- A `JSON` field with `schemaFrom` validates against the schema in the row its sibling reference
  names (`setting-values.value` against the setting definition's `schema`).
- `checks::config_type_problems` (P10–P15, run where `wiring` builds the registry) refuses a
  config type with a `serverOnly` field, a reference to an unknown target, a `schemaFrom`
  without a reference sibling, a `personalField` that is not a user lookup, a schema the
  meta-schema refuses, a cycle of required references between types, and a bad `within`.

## Provenance and tree membership

`core`, `module:<id>` (a `package_resource` row), `platform` (a row an `ownership` hook claims:
a user collection's audit field rows), else `tenant`. `modified`: the recorded hash is not the
row's. `inTree` = not personal, of a writable type (not `readOnly`), and (tenant, or a modified
package item): a tree names only what a plan may write (spec p2/31 R7), so a seeded catalog row
whose recorded hash is stale stays out.

## Personal rows (`core_metadata::personal`, `core_authz::personal`)

A type whose collection names a `personalField` holds shared rows (the field is null) and personal
rows (the field names a user), spec p2/22 P1–P8. The generic routes, the config tree, exports and
the `find_by` lookups see shared rows only: `core_authz::read_scope` narrows reads, and
`store::list_shared` serves the rest. A personal row is written only through `/api/me/<type>`, by a
`Pipeline::for_owner` pipeline: the server sets the owner, a request naming one is refused, another
user's row answers `404`, the type's hooks do not run, and the write leaves no history and no event.
A reference guard ignores a personal row, so it never blocks a delete. Anonymizing a user removes
their rows (binding `personal-rows`).

## Guards (`guards::references::ReferenceGuard`, hook name `reference-guard`)

Bound by `kn_core::wiring::bind` to every config type: the delete guard right after
`SystemDefinitionGuard`, the validator last.

- **G1**: a by-key or platform reference names an existing target (`reference` at its pointer;
  a pointer an earlier check reported is skipped). By-id references are p1/03 R16's.
- **K1**: a composed natural key that collides with another item's (`409 UNIQUE_VIOLATION`).
- **G2**: a delete whose cascade set has a `restrict` dependant outside it is `409 IN_USE`
  (`meta.dependants` (first 50), `meta.dependantCount`); `?confirmDestructive=true` does not
  override it. It is the only "in use" check of every config type: field types and unique
  constraints have none of their own.
- **G3**: the cascade set's other items are deleted as `Actor::Definitions`, each with its
  history.
- **G4**: a rename of a by-key target is refused while by-key references name it.
- **G5**: a write that closes a cycle of required references is refused (only for a type on a
  cycle of required types, `ConfigTypes::may_close_required_cycle`). It reads the whole tenant's
  graph per write, so a batch of writes (a reset) judges it once instead (below).

Package installs (the loader) do not run the pipeline's hooks; package content is checked by
P10–P15 and the package checks.

## The export (`core_authz::config_export`, `core_metadata::export`, `core-config-tree`)

`POST /{slug}/api/admin/config/exports` (spec p2/20, its annex, kn-protocol
`openapi/core/config-exports.yaml`) answers one complete file set or refuses. One read-only
transaction runs the annex's program: both SHARE guards, the frozen platform facts (tenant,
guard identities, `export.*` values, `setting_definition`, `package_state`, the platform-admin
fact), the shared metadata fence, the narrowing, then admission (`API_ACCESS`, `VIEW_SETUP`,
`CUSTOMIZE_APPLICATION`, not a portal user), the package check and the reads.

- Reads are strict where `config::load` is lenient: a row without a unique natural key or a
  reference without a target refuses (`EXPORT_REFERENCE_UNRESOLVED`); nothing falls back to a
  UUID. `export.max-items` bounds every config row read, tree or not.
- Selection (`export::select`): omitted roots are the tree, `roots: []` nothing. Closures walk the
  tree's items only; `dependants-with-dependencies` freezes the reverse closure first. Excludes
  come off last. Targets outside the selection, platform rows included, become
  `externalRequirements`.
- A type the caller cannot read or a hidden field of a selected type refuses the whole export
  (`EXPORT_INCOMPLETE_VISIBILITY`). `protected` and platform-exposure setting values are in no tree
  for any caller (spec p2/31 C14): `PlatformRows::platform_managed`, so `inTree` is `false` on the
  read API too. As a root, one is `ROOT_NOT_EXPORTABLE`, or `404` where the read API hides it.
- `core-config-tree` is the codec: paths, sidecars, overlays, digest, `verify`. It has no database
  or HTTP dependency, so `kn config export` verifies with the same code.
- A field's `sidecar: {extension}` publishes `x-kn-sidecar`: the string leaves the item file for
  an exact-bytes sidecar. The manifest records it; hydrate puts it back.

## Plan and apply (`core_authz::config_plan`, `core_config`)

Spec p2/31. `core_config` is the pure half: `tree` reads a request's files into items, overlays
and sidecars (`Received`, checked against `TreeLimits` while reading), and `plan` compares them
with the tenant's rows and orders the steps. It has no database. `core_authz::config_plan` is the
coordinator of `POST /api/admin/config/plans`, `…/applies` and `…/approvals`:

- A plan holds no write lock, reads under the export guards, and leaves no row, history, event or
  cache change. It is not stored: its id is its digest, and the client sends the tree back.
- **The plan checks views, fields and validation rules** (kn-dev spec p8/17 R9–R15). After `for_caller`,
  `config_plan::save_problems` runs the definition-only save checks of every created, updated or
  replaced `ui-views`, `fields` and `validation-rules` item that is writable and differs from the stored one, against
  the plan's **end state** (`core_metadata::plan_checks::EndState`: the snapshot with the desired
  items laid over it, the deletes and their cascades taken out), as the planning caller. Each
  check is one function with two callers, the apply's hook and the plan: `views::plan_problems`
  (name, offer, size, `core_views::validate` over a `TenantCatalog` of the end state, the outlet,
  `assigned-view`), `rules::plan_problems` (a rule's formula over the end-state collection, its
  protected fields, calendars and `errorField`; the limit of rules per collection stays at apply)
  and `plan_checks::field_problems` (the `FieldRules` row checks, formulas against
  the end-state collection, picklists, rollups, auto-number, owner rules, conditions). A `flows` item's
  scripts are checked too (`plan_checks::RowCheck`, kn-core `scripts`; kn-dev spec p8/42 R20). Which hook
  runs where is the closed list `plan_checks::CLASSIFIED` (a test fails on a bound validator it
  does not name): the author limits, the DDL, required fields on stored rows, backfills, quotas
  and the condition violations stay at apply. Any problem, with `metrics`' and icons', refuses the
  plan `422`, one error per problem with the apply's code, `meta.item {type, key}` and a pointer
  into its item (files form: `/data/attributes/files`, the item named in `detail`), at most
  `config.plan.max-problems` (past it the last error says `meta.truncated: true`). The checks add
  nothing to the digest, and the apply runs every check again. A plan with no such item reads
  nothing more.
- **Order.** Steps follow `Graph::order`: references first, and each type after the types its
  collection's `applyAfter` names (`metadata/system/collections/*.json`, spec p2/08). A save that
  looks up another config type needs one of the two. Declare an `x-kn-ref` where a delete of the
  target should be refused and a missing target reported by the plan; use `applyAfter` where the
  save only needs the order (`connected-apps` after `profiles`). DB tests: `authz_it::config_order`.
- An apply is one connection, one physical transaction, one deadline. It takes the universal lock
  order of p2/20 (catalog guard `SHARE`, tenant guard, the UI fence, the metadata fence, then
  `core_authz::grant::LOCK_KEY` when the plan's `touchesAdministrators` says so), admits the caller
  under those locks with `authz_revision` equal to the stamp, narrows with `narrow_for_apply`,
  takes the tenant's DDL lock, recomputes the plan and compares digests (`PLAN_STALE`).
- Writes run through `Pipeline` as `Actor::User` with the apply's `ApplyContext`: every hook runs,
  on the principal pinned at admission, so a consented lockout commits with its later steps.
- Before commit `run::converge` reads every affected item back; a difference rolls back with
  `APPLY_NOT_CONVERGED`. `check_security_commit` then judges the last administrator on the whole
  result, and public DDL runs last, under `config.apply.public-ddl-lock-timeout-ms`.
- A lock wait that ends is `503 SCHEMA_BUSY`, at the administrator lock too. Lock waits have their
  own budget, `config.apply.lock-timeout-ms`, apart from the deadline.
- Which caller may write a step is outside the digest (`unwritable` on the plan; `422
  ITEM_NOT_WRITABLE` at apply, before destructive consent). Each entry carries its `reason`
  (`setting`, `permission`, `delegated`, `activation-needs-session`, `read-only`; kn-dev spec
  p5/15 C8). A protected setting is refused for every caller, at the plan. A delegated caller's
  plan, consent and attribution follow `docs/authorization.md` → Delegated requests (C6–C11).
- `core.config.approvals` carries the `credential-issuance` tag, so the edge refuses a PAT, and
  core refuses it again by `amr`. The apply on a PAT consumes the approval in its own transaction,
  after rechecking that the approver is active, admitted, sees the tree and can write each step.

- A plan that sets or changes a field's `applicableWhen` (kn-dev spec p8/13 Q2) carries
  `meta.conditionViolations`: per such field `{type: "fields", key, count, complete}`, the stored
  records that break the condition as the plan leaves the field (a value where it does not apply,
  a blank where it applies and is `required`, or an evaluation error), counted by
  `core_metadata::conditions::violations` in pages of 500 up to
  `config.plan.condition-check-max-records` (`complete: false` past it; `0` skips the scan). The
  count changes nothing: a record is judged at its next write that touches the field or a source.

### The items form (kn-dev spec p5/20)

In place of `files`, a plan, apply or approval may send `items` (`[{configType, content}]`) and
`deletes` (`[{type, key}]`): always `merge`, never with `files` or a bundle (`400`), and an empty
form is `422 TREE_EMPTY`. After the export load, `core_config::tree::items::derive` makes the
authored tree a client would send (each item at spec p2/20's path for its natural key, canonical
pretty content, an `x-kn-env` literal as a `$knEnv` placeholder plus an entry of the request
environment's overlay), so the tree digest equals the files form's. `items::deletes` checks each
delete (an in-tree tenant item of a config type, not also written, named once; else
`TREE_INVALID`, then `ITEM_NOT_WRITABLE` for a package, platform, personal, audit or read-only
row) and puts it in `Desired.deletes`, which `plan::compute` joins to the delete set: a delete is
a destructive step with its cascade, inside the digest, so other deletes at apply are
`PLAN_STALE`. Problems point into the request (`/data/attributes/items/<n>/content…`). An items
request records an empty `tree_digest` when it has no plan. kn-cli's `kelta config` is its client.

### Bundles (spec p2/36)

A request's `bundle` member (`core_config::bundle`: the manifest, the seed records, the bundle
digest, the seed ids) makes a plan a bundle plan: always `merge`, a sealed tree, the manifest's
`requires` checked against the Core package version and `package_install`. Each item is decided by
the bundle's provenance (`bundle:<name>` in `package_resource`): `create` and `update` stamp a
`CREATED` row, an existing row without the bundle's provenance is `adopt` (only an `ADOPTED` row is
written), a tenant edit is `keep-modified`, a tenant delete `keep-deleted`; an item an upgrade drops
is a destructive `delete` when unedited and an `orphan` (its provenance row dropped) otherwise. The
`keep-*` steps write nothing and never make a plan non-empty. Apply writes the stamps after
convergence, hashing the row as it stands, and `package_install` with the bundle digest, in the
apply's transaction.

Seed records are inserted after the config commit and echo, in their own transaction, through
`core_api::records::seed` as the caller (every admission, hook and event of `POST /{collection}`),
with the derived id `bundle::seed_id`; references become the ids of the records they name, and
records insert after what they reference. Their provenance rows (`seed:<collection>`, no hash) are
written in a later transaction. A seed failure leaves the config applied: the answer is `201` with
`meta.outcome: "seed-failed"`, the log row is `partial`, and the next apply of the same bundle
resumes. A record present with provenance is kept, one deleted by the tenant is never recreated.

### Managed by git (spec p2/37)

`core_authz::hooks::ManagedByGit` is a stage 1a hook of every config type: under the tenant's
`config.managed-by-git` at `block`, an `Actor::User` create, update or delete outside an apply is
`403 CONFIG_MANAGED_BY_GIT`. Platform writers, platform admins and personal rows pass. A bundle is
refused at plan and apply. `GET /{slug}/api/admin/config/state` (`VIEW_SETUP`) answers the mode, the
last `applied` row and the count of config `record_version` rows since it that were not an apply's
(`null` both before any apply). The UI manifest carries the mode as `managedByGit`.

## The read API (`core_authz::config_api`)

`/{slug}/api/admin/config/types`, `…/types/{type}` (with `schema`), `…/types/{type}/items`
(`filter[key]`, `filter[provenance]`, `filter[inTree]`, paged 100/1000), `…/graph`
(`filter[type]`), `…/types/{type}/items/{key}/dependants` and `…/dependencies` (`maxDepth`).
`VIEW_SETUP` (`403`), never a portal user; a delegated caller also needs each type's read
permission on the meet, the graph leaves out the types it cannot read, and each `config-types`
resource serves the caller's `readable` and `writable` (kn-dev spec p5/15 C6); `404 NOT_FOUND` for an unknown type; `400
INVALID_QUERY` with `source.parameter`. A caller who is not a platform admin does not see
values of `platform`-exposure settings, nor their nodes and edges. An item's `links.self` is the
items list filtered to its key (there is no single-item route).

Each item carries `packageUpdate` (spec p2/41 R25): true when the row is `CREATED` by a package,
modified, and the embedded package now ships content whose stored hash differs from the hash the
row was installed from. `…/types/{type}/items/{key}/packaged` answers the embedded item form
(`packaged-config-items`, id `<type>/<key>`, attributes `configType`, `key`, `item`) under the
same `VIEW_SETUP` and type read; a deleted package row still has one, an `ADOPTED`, bundle or
tenant row is `404`. Fields the caller's field grants hide are left out. Each item also carries
`deleted`: the items list keeps a package row the tenant deleted (`KEEP_DELETED`) that this binary
can re-create, with `deleted: true`, its packaged item form as `content`, `modified` true and
`inTree` false.

## Reset (`core_metadata::reset`, `core_authz::config_reset`, p2/41)

`POST /{slug}/api/admin/config/item-resets` (one row by `configType` and `key`, or
`scope: "admin-ui"`) and the platform admin's
`POST /{slug}/api/admin/tenants/{tenantId}/config/item-resets` put package rows back to the
embedded content through `Pipeline`, one transaction, the tenant fence first. One engine serves
these routes, `kn-core ui reset` and p2/31's apply `reset` step; `provenance::record_reset`
cleans an updated row's provenance and `provenance::record_recreated` records a re-created row
`CREATED` with its new id (D7). The engine orders its writes dependencies first in the graph the
reset leaves and judges G5 there once (`reset::in_order`, `references::required_cycle`); each of
those writes runs on a `Pipeline::with_judged_cycles` clone, whose reference guard skips its own
G5 for exactly those items and runs every other check. Rules, answers and collisions:
[`runbooks/admin-recovery.md`](runbooks/admin-recovery.md).

## Setup audit and config history (p2/19)

`GET /{slug}/api/admin/config/audit` (`core_authz::config_audit`, kn-protocol
`openapi/core/config-audit.yaml`) is the setup audit trail: a read of `record_version` across the
config types the caller has Cedar READ on for every row, newest first by (`created_at`, `id`).
Personal types (`personalField`, such as `ui-menus`) are left out. Filters:
`filter[configType][eq]`, `filter[recordId][eq]`, `filter[actorId][eq]` (wire ids, kn-dev spec
p10/09 R23; the record id's prefix names its type), `filter[since]`,
`filter[until]` (RFC 3339; the range defaults to the last `history.audit.default-range-seconds`
and may not exceed `history.audit.max-range-seconds`). Pages are a live keyset: `next` carries
`filter[before]` (the entries just older than the last one served) and `prev` carries
`filter[after]` (the entries just newer than the first one served, still newest first), opaque
positions bound to the filters and the resolved range (a tampered or moved one is `400`, both at
once is `400`); `page[number]` is `400`. The links are the JSON:API set (spec p2/40 rule 10):
`first` the newest page, `last` the oldest page of the resolved range (`filter[after]` the
range's start), `prev`/`next` `null` when no entry lies that way; `meta.page` has `size` only
(kn-protocol's `keysetPageMeta`, no count). The extra row of each page answers its own
direction, and one single-row probe the other. `changedFields` lists only tracked fields the
caller's field security does not hide. `Cache-Control: private, no-store`.

Every entry's `links.self` (spec p2/40 rule 4) is `GET /{slug}/api/admin/config/audit/{id}`, the
id `<configType>/<recordId>/<versionId>` (both wire ids) percent-encoded as one segment (`%2F`; the edge's
`/api/admin/**` route keeps it in one segment). It runs the list's caller check and readable
types and serves the entry with the list's projection; a malformed or unknown id, a type the
caller cannot audit now, another record's version or another tenant's entry is `404 NOT_FOUND`.
The range settings do not apply to it.

History routes of a config type (`/api/{type}/{id}/_history`, `…/_history/{n}`, `…/_diff`,
`/api/{type}/_history`) need `VIEW_SETUP` from a non-portal user besides the type's READ (spec
p2/19 annex §5, option A): otherwise `403 FORBIDDEN`, detail "Reading the config needs the
VIEW_SETUP permission". Config edits go through the generic record API, which validates,
authorizes and versions every write.

## Seal rules (p2/47)

`seal-rules` is a config type of `MASTER_DETAIL` rows under a user collection, keyed
`<collection>:<name>` (as `validation-rules`). A rule is a boolean `condition` over the collection's
own fields, judged on the **stored** record: while it is true, an update (unless every changed field
is in `allowedFields`) or a delete is refused `409 RECORD_SEALED`. The check is `SealHook`
(`core_metadata::seal`), run by the pipeline's `update_admission` and `delete_if` on the locked
row, after the owner scope, personal reach and placement and before the precondition and the
approval lock (R13). `overrideBy` names a permission (`OVERRIDE_SEAL` in the core catalog) that
passes the rule; a used override writes the audit event `record.seal-overridden` in the write's
transaction, and every rule write writes `seal-rule.changed`. A platform writer other than the
approvals writer is exempt; every other actor is bound. The attributes `active`, `condition`,
`operations`, `allowedFields` and `overrideBy` are access attributes (`"access": true`): a plan
that changes one is a destructive step, so a git apply needs the signed approval. Its graph edges
name the fields the condition reads and `allowedFields`. A rule write bumps the collection's
definition version, as a validation rule's does. The limit is
`metadata.seal-rules.max-per-collection` (default 10).

## Record actions (p8/23)

`ui-record-actions` is a tenant config type keyed by `name` (`tenant.<key>`; `VIEW_SETUP` to read,
`CUSTOMIZE_APPLICATION` to write; quota `quota.ui-record-actions`, default 200). One row is one
button on a collection's record page; see `docs/ui-routes.md` → Record actions for the kinds, the
save checks (`core_metadata::record_actions`) and the manifest's `recordActions`. Its edges: the
`collection` and `profile`, a `flow` action's flow, a `create-related` child collection and the
child's field. Config export, plan, apply and the git tree handle it as any config type.

## Decision tables (p10/05)

`decision-tables` is a tenant config type keyed by `name` (`VIEW_SETUP` to read,
`CUSTOMIZE_APPLICATION` to write). A table has typed `inputs` and `outputs`, a `hitPolicy`
(`first`, `unique`, `collect`), a `noMatch` rule (`empty`, `error`), ordered `rows` (`when` over the
inputs only, `then` a typed value per output) and embedded `tests`. A save, a config plan step and a
git apply compile every `when` and `then` (no clock, lookup or `DECIDE`, so a table is a pure
function of its inputs), refuse identical `unique` conditions, and run the tests: a failing test is
`422 DECISION_TEST_FAILED` and nothing is stored (`core_metadata::decisions`). `POST
/api/decision-table-evaluations` dry-runs a table; the flow tool `decision.evaluate` and `kn config
test decision-tables` run the same evaluator (`core-decisions`). Limits are the `decisions.max-*`
settings.

`PRIORVALUE(field)` and `ISCHANGED(field)` compile only in a validation rule
(`Engine::compile_rule`): the engine rewrites them to reads of the private name `__prior__<field>`,
which the rule stage fills from the stored record (`RuleHook::check` receives `before`). Every
other surface, a seal condition included, answers `FORMULA_INVALID` with the diagnostic
`PRIOR_VALUE_UNAVAILABLE`.

## Validation rules (p2/26)

`validation-rules` is a config type of `MASTER_DETAIL` rows under a user collection, keyed
`<collection>:<name>`. Its graph edges name the fields `errorConditionFormula` reads and
`errorField`, so a used field cannot be deleted. A rule write takes the tenant's DDL lock, which
serializes the limit count, and bumps the collection's definition version: rules change a pod's
view through `ConfigChanged` only, and a stale write finds the new version after its statement. The
collection is also an authorization compiler input: a rule that reads a field hidden from a caller
closes that caller's write by `evaluateOn` (spec p2/24 §1). Stage 8a runs for every caller but a
platform writer and the delete cascade's lookup clear.

## Themes (p2/23)

`ui-themes` is a config type keyed by `name` (`docs/ui-routes.md` → Themes). A setting value can
reference a config item: `ui.theme.active`'s definition schema carries an `x-kn-ref` to
`ui-themes` by key with `onDelete: restrict`, and `setting-values.value` takes its schema from the
definition (`x-kn-schema-from`), so the walker finds the reference in a tenant or profile value.
G1 refuses a value that names no theme, and G2 keeps the theme a value names.

## View templates (kn-dev spec p8/33)

`ui-view-templates` is a config type keyed by `name`: `kind` (`view`, `detail.page`) and
`definition` (`view-template.v1`, a `view.v1` with fill markers), quota `quota.ui-view-templates`.
Its hook checks the definition's shape and, on create, that a caller's name starts `tenant.`. The
fill is `kn-ui-core`'s; the server never fills. It is not a manifest input.

## Trees (kn-dev spec p2/42)

`ui-hierarchies` (table `ui_hierarchy`, migration `0115`) is a config type keyed by `name`, read by
every member and written with `CUSTOMIZE_APPLICATION` or `MODIFY_ALL_DATA`. `levels` is kn-protocol's
`ui/ui-hierarchy-levels.v1`: each level a collection (an `x-kn-ref` by key, restrict, so G1 refuses a
missing collection and G2 keeps a named one), its label, and either `parent: {level, field}` or
`recursive: <self lookup>`. The validator `ui-hierarchy-rules` (`core_metadata::hierarchies`)
checks the shape (a closed schema: no join chain, read-model field or status history, C2, C3) and
the order: keys unique, the first level has no parent, a parent names an earlier key, every other
level has a parent or recurses (code `level`, `400`). Field names are not checked at write: a name
the collection does not serve answers the level's read `400 INVALID_QUERY`.

## Document templates and assets (kn-dev spec p6/12)

`document-templates` (table `document_template`) and `document-assets` (`document_asset`) are
config types keyed by `key`, read with `VIEW_SETUP` and written with `CUSTOMIZE_APPLICATION`,
`fieldGrants: false`, migration `0110_document_templates.sql`. A template's layout is the block
tree of kn-protocol's `documents/document-template.v1`; its `collection`, `permission`, `theme`
and every image block's `asset` are `x-kn-ref` edges (restrict), so G1 refuses a missing asset and
G2 keeps a used one. The save check is `core_documents::templates::Rules` (`docs/documents.md` →
Templates and assets); a field a template uses cannot be deleted (the `fields` delete guard
`document-template-field`, `409 IN_USE`), because a multi-hop path is no single graph edge.
`document-assets` is `listOmit: ["content"]`: a list and a `_history` list leave the image out,
a single read answers it (`CollectionSpec.listOmit`, core-api `records`).

## Form templates (kn-dev spec p6/17)

`form-templates` (table `form_template`, migration `0442`) is keyed by `key`, read with `VIEW_SETUP`, written with
`CUSTOMIZE_APPLICATION`, `listOmit: ["source"]`. Its shape is kn-protocol's `documents/form-template.v1`. An item holds one of `source`
(an uploaded PDF) and `layout` (a designed form, kn-dev spec p6/18 part B; an `image`'s `asset` and the `theme` in it are `x-kn-ref`s). `runAs`, `writes`, `signer`,
`permission` and `readPermission` are access attributes: `runAs` passes `RunAsCovered`, and a delegated caller's save is inactive
(`DelegatedDraft`). The save check is `core_documents::forms::hook`, which also draws the blank form in the sandbox. Each version is in
the item's history; a started form keeps the version it began with.

## Message templates (kn-dev specs p2/07, p8/45)

`message-templates` (table `message_template`) is keyed by `key` and `locale`, read with `VIEW_SETUP` and
written with `CUSTOMIZE_APPLICATION`. An item has `html` (and `text`) or a `body`, never both; an
export carries the one it has, and changing one to the other in a patch sets the old one `null`. The
save check is `core_metadata::message_templates::errors`, the same for an import, a plan's apply and a
module's packaged rows. [`metadata-package.md`](metadata-package.md) → Notification templates.

In setup, `/message-templates` (`core.message-templates`, `VIEW_SETUP`) lists them, and its `/new` and
`/:id` (`CUSTOMIZE_APPLICATION`) are kn-shell's `kn.message-template-new` and
`kn.message-template-editor`. The generic config page still edits an item as its fields. The editor's
preview is `POST /message-template-previews`; its `source` is the HTML and text templates a `body`
makes, from which an author may go on in HTML.

## Metrics (kn-dev spec p8/09)

`metrics` is a config type of the core package (`readPermission` `VIEW_SETUP`, `writePermission`
`CUSTOMIZE_APPLICATION`); its JSON members are `metric-definition.v1`'s. `core_authz::metrics` checks
an item against the tenant's metadata as the write finds it (R2–R5) as a stage hook, and
`config_plan::compute_plan` runs the same check on every changed `metrics` item against the plan's
end state (Plan and apply), so one plan may create a collection and a metric over it:
`422 METRIC_INVALID` with `meta.problems` (items form: `/data/attributes/items/<i>/content/<member>`;
files form: `/data/attributes/files`, the item named in the detail). The references (`collection`,
`timeField` and every field name in `measure`, `filter` and `dimensions`) are `x-kn-ref`s, so deleting
or retyping a field a metric uses is `409 IN_USE`. A view's literal `metric` source is a view → metric
edge (`graph::view_edges`). Members read metrics through `GET /api/metric-definitions`
(`docs/query.md` → Metrics).

## Org node types (kn-dev spec p9/01)

`org-node-types` (table `org_node_type`, migration `0128`) is a config type of the core package
keyed by `name`; every member with `API_ACCESS` reads it, `MANAGE_ORG_TREE` writes it, and an
agent writes it only through a plan (C10). `allowedParents` is `org-node-type-parents.v1`: type
names by key (`x-kn-ref`, restrict, so G1 answers `400 reference` at an unknown item and G2
refuses deleting a type another type lists). The validator `org-node-type-parents`
(`core_org_tree::types`) adds what the schema does not say: `root` lists none
(`400 rootTypeHasNoParents`), every other type 1–50 (`400 minItems`), each once
(`400 uniqueItems` at the second occurrence). The delete guard `org-node-type-in-use` refuses
deleting a type a node has (`409 IN_USE`, `meta.dependants` naming the nodes at `/nodeType`).
A narrowed list judges only later node writes: nodes already placed stay (R4). The nodes
themselves, `org-nodes`, are data, not config: in no tree, export, plan or bundle
(`docs/schema.md` → Org tree).

## Org node templates (kn-dev spec p9/12)

`org-node-templates` (table `org_node_template`, migration `0160`) is a config type keyed by
`name`: a node type (not `root`), node settings, an optional first-admin profile and seed records
in p2/36's seed shape (`org-node-template-seed.v1`). The validator `org-node-template-checks`
(`core_org_tree::templates`) refuses `rootTypeReserved`, `settingNotNodeScoped` (a key whose
definition has no `org-node` scope or is `protected`) and each value's schema failure at
`/data/attributes/settings/<key>`, `profileNotAssignable` (a service or delegation profile),
`seedCollectionNotNodeScoped`, `seedReference`, a duplicate key and `seedCycle`. The writer must
be allowed to write each value (R3): core-authz's `SettingAccess` is also bound on the type and
answers `403 FORBIDDEN` at `/data/attributes/settings/<key>`, and a plan marks such a step
unwritable with `reason: setting` (`config_plan`). Writes are `root-only` with `MANAGE_ORG_TREE`;
a node admin with `MANAGE_ORG_TREE` reads them (`node_admin::COLLECTIONS`).

`POST /{slug}/api/org-node-provisions` (`kn_core::org_lifecycle::provision`, `subtree-admin`)
makes a node from one, in one `TenantTx` at the caller's binding: the node through the record entry
as the caller (`core_api::records::composed_call`, `Origin::Composed`: every 01 and 07 check, the
tree lock held to the commit), the template's values at the node as
`PlatformWriter::ORG_NODE_PROVISION` (closed to `setting-values` creates: the template is their
authority, R10), the seeds through the record entry as the caller with UUIDv5 ids
(`templates::seed_id`) in reference order, and with `admin` the first admin through 07's invitation
(`core_authz::org_invitations::send`, pointers at `/data/attributes/admin`). A refusal of the
template's part carries `meta.template.member` (`/settings/<key>`, `/seed/<i>`) and the pipeline's
own pointer in `meta.pointer`; nothing is left. `201`, no `Location`; audited
`org-node.provisioned`.

## Assignable profiles (kn-dev spec p9/07)

`profiles.assignableProfiles` (`assignable-profiles.v1`: profile names, sorted on write, each an
`x-kn-ref` by key, so G2 keeps a named profile) is the ceiling of a node admin bound with the
profile: it grants only a listed profile whose system permissions are within its own and whose own
list is within its own (`core_authz::node_admin::judge`, `403 PROFILE_NOT_ASSIGNABLE`). Empty by
default: a profile without a list administers no one below the root. A root binding is not bounded
by it. `GET /api/assignable-profiles` lists the caller's set (`docs/authorization.md` → Node
administration).

## Icon names (kn-dev spec p8/14)

A member whose generated schema carries `x-kn-icon: true` holds a name of the icon set
(kn-protocol `ui/icons/icon-names.json`, R3): a `FieldSpec` with `"icon": true` (the `icon` field
of `ui-routes`, `ui-menus`, `ui-setup-categories` and `collections`) or a kn-protocol schema that
marks one (a menu item's, a hierarchy level's, a picklist value's `icon`). One function decides,
`core_views::icons::is_valid`, shared by core-metadata, core-authz, the view validator and
kn-ui-core. The validator `icon-check` (`core_metadata::icons::IconCheck`), bound to every config
type whose schema marks a member, answers `400 iconUnknown` at the member's own pointer
(`/data/attributes/items/2/icon`, `/data/attributes/picklist/values/1/icon`), `meta.icon` the
name. A name the stored item already holds at the same pointer is not judged again, so an
unrelated update of an old row passes; `migrate`'s `clear-unknown-icons` step cleans those
(`docs/schema.md`). `config_plan::compute_plan` runs the
same check on every changed item: `422 ICON_UNKNOWN` with `meta.problems` (items form:
`/data/attributes/items/<i>/content/<member>`; files form: `/data/attributes/files`, the item
named in the detail).

## Field display (kn-dev spec p8/14)

A `fields` item's `display` (kn-protocol `metadata/field-display.v1`, the column `field.display`)
says how the field's value is shown: `format` (a value format), `icon`, `valueIcon: "flag"`,
`rules` (at most 10 `{when, icon?, tone?}`) and `align`. The validator `value-display`
(`core_metadata::value_display`), and a config plan through `plan_checks`, answer `400`:

- `formatMismatch` at the member's pointer: the format's kind does not fit the field's type (R18,
  `format_kinds`: INTEGER and LONG take `integer`, `number`, `unit`; AUTO_NUMBER takes none, its
  value is text), or a member does not fit the kind, or `minDigits` is above `digits`
  (`core_views::value_format::problems`, shared with the view check and kn-ui-core); a `valueIcon`
  on a field that is not text or a picklist;
- `FORMULA_INVALID` at `display/rules/<i>/when`: a rule that does not compile, does not return
  BOOLEAN or reads an encrypted field (`meta` diagnostic `PROTECTED_FIELD`).

A write that leaves `display`, `fieldType` and `formula` as stored judges nothing. The served
collection schema carries `display` with each rule that reads a field the caller cannot read left
out. A `list-views` row's `columnDisplay` (`column-display.v1`, at most 50) holds the same display
per column: `list-view-rules` answers `columnUnknown` for a key that is not one of its `columns`,
then judges each entry against its field as above. A metric's `format` and a view prop marked
`x-kn-value-format` get the member check. `formats.currency.default` (tenant, `client`) is the code
a currency value takes when neither the record nor the format names one.

## List views (p2/28)

`list-views` is a config type of `MASTER_DETAIL` rows under a user collection, keyed
`<collection>:<name>`, with personal rows (`ownerId`, spec p2/22). Every field name it holds
(`columns`, `filters[].field`, `sort[].field`, `groupBy`, the `modeConfig` fields) is an `x-kn-ref`
to `fields` `within: {attribute: "collectionId"}`, so G1 refuses an unknown name and a shared view
keeps its fields (G2, `409 IN_USE`); a personal view is no graph node and restricts nothing (P5).
The hook `list-view-rules` (`core_authz::list_views`) checks the rest against the collection's
served definition: each filter through `core_query::grammar::filters`, the sort and group fields
sortable, the mode fields' types (`laneField` `PICKLIST`, `dateField` `DATE`/`DATETIME`,
`imageField` `URL`), `pageSize` up to the largest `ui.list.page-sizes`, one default per collection
and owner (`409 DEFAULT_VIEW_EXISTS`, `meta.existing`), and `ui.list-views.max-personal-per-collection`
(`400` at `/data/attributes/_record`). `readThrough: "collectionId"` narrows every read to views of
collections the caller may read (C13).

**Tree** (kn-dev spec p9/05 R25, R26, §5 Q2): `list-views` is `treeScope: root-write`. Every
binding reads the shared views of the collections it may read (a view of a `root` collection is
not readable below the root, through `readThrough`); only a root binding writes a shared view
(`403 ORG_NODE_READ_ONLY` below it, and the table's `org_root_write_*` policies), while a node
user writes personal views through `/api/me/list-views`. A shared view's filter constants are the
same at every node: a view that names one customer's data is the provider's to avoid.

## Flows (p3/02)

`flows`, `flow-tools` and `trigger-types` are config types keyed by `name`, `key` and `key`
([`flows.md`](flows.md)). A flow's references are in its JSON: `trigger.type` is an `x-kn-ref` to
`trigger-types` and every task's `tool`, at any depth of `definition` (parallel branches, map
iterators), an `x-kn-ref` to `flow-tools`, both by key with `onDelete: restrict`. A subflow tool's
`flow` is a `STRING` reference to `flows`, so G2 refuses deleting a flow a tool names (`409
IN_USE`). The definition's own checks are `422` from the hook `flow-rules`, which short-circuits
the reference guards: an unknown tool is `FLOW_TOOL_UNKNOWN`, not `400 reference`.

## Messages (p2/41)

`ui-messages` is a config type keyed by `key` and `locale` (both immutable), with history,
provenance and `ConfigChanged`; reads need `VIEW_SETUP`, writes `CUSTOMIZE_APPLICATION` or
`MODIFY_ALL_DATA`, and `quota.ui-messages` (default 5000) counts the rows, seeded ones included.
The hook `ui-message-rules` (`core_metadata::ui_messages`) answers `400` field errors:

- `text` is a string, or a plural map (`zero`, `one`, `two`, `few`, `many`, `other`) that holds
  `other`; each text at most 2000 characters. It is plain text: markup is stored as written and
  the shell renders it as text.
- `messageKeyReserved` (at `key`): a create whose key the core package does not ship must start
  `tenant.` or `label.`. A locale variant of a packaged key is allowed.
- `messagePlaceholders` (at `text`): a write to a packaged key keeps exactly the `{name}`
  placeholders of the packaged text, the union over its packaged forms and locales: every form
  uses only those, and the row uses all of them. The packaged text is read from the embedded
  package, so the rule binds at the write and an upgrade never rewrites an edited row.

Every write takes the tenant fence (UI input shared, then the tenant's metadata exclusive) before
its row locks (`Tx::security_fence`, R27). The catalog's delivery and the label overlay are in
`docs/ui-routes.md` → Messages.

Area `identity` (spec p5/02 C9) holds kn-identity's copy: only a packaged `module.kn-identity.*`
key may carry it (`messageAreaReserved`, `400` at `area`), a locale variant of a packaged key takes
the packaged row's area, and `GET /api/ui/messages` never delivers it. Writing an `identity` row
or a `label.auth-methods.*` row needs `MANAGE_USERS` (`identity-copy-permission`, `403
FORBIDDEN`).

## Sign-in methods (p5/02)

`auth-methods` is a config type keyed by `name` (`name` and `kind` immutable), with history,
provenance and `ConfigChanged`; reads need `VIEW_SETUP` or `MANAGE_USERS`, writes
`MANAGE_USERS`. `kind`, `enabled`, `userTypes`, `provider` and `mfa` are access attributes
(`x-kn-access`): a plan lists their change under `access`, and a PAT changes them only with
`config.apply.destructive-by-pat`. Each tenant is provisioned with the seeded `password` row (`userTypes` `["INTERNAL", "PORTAL"]`), in
the transaction that creates it. The hook `auth-method-rules` (`core_metadata::auth_methods`):

- checks `userTypes` and `mfa` against `auth-method-user-types.v1` and `auth-method-mfa.v1`;
- `400 AUTH_METHOD_NOT_SERVED` at `userTypes/<i>` or `mfa/required` for a value this release
  does not serve (user types `INTERNAL` and `PORTAL`, MFA rule `never` today); `400 AUTH_METHOD_PROVIDER_UNEXPECTED` for a
  `provider` on a kind that names none;
- serves the kinds `password` (`INTERNAL`, `PORTAL`), `oidc` (`INTERNAL` only, a provider
  required; spec p5/06) and `magic-link` (kn-dev spec p5/10: `PORTAL` only, so `INTERNAL` is
  `AUTH_METHOD_NOT_SERVED` at its index; no provider; at most one row, by the duplicate rule
  below). No `magic-link` row is seeded: a tenant with a portal adds `{name: "magic-link", kind:
  "magic-link", userTypes: ["PORTAL"]}`. A `magic-link` row is never a usable `INTERNAL` method,
  so it neither satisfies nor trips the lockout guard (`locks_out` skips it);
- `409 AUTH_METHOD_DUPLICATE` (`meta.existing`) for a second row of one kind and provider;
- sorts `mfa.profiles` on write.

The lockout guard (`auth_methods::lockout`) is not a per-write hook: every path that writes a row
(the record routes and seed batches, config apply, module package apply, the package loader and
provisioning, reset) runs it once, after its last write and before its commit, under the tenant's
metadata fence (`security_metadata_exclusive`, taken before the row locks). A transaction that
leaves no enabled method whose `userTypes` holds `INTERNAL` is `409 AUTH_METHODS_LOCKOUT`
(`meta.userType: "INTERNAL"`), so a delete-then-create passes when its end state does. A config
plan judges its planned end state (`core_config::plan`): it marks every `auth-methods` step
`blocked` with `blockedBy: AUTH_METHODS_LOCKOUT`, and its apply is that `409`. Migration `0091`'s
deferred constraint trigger is the database's backstop.

kn-identity reads the enabled rows through `GET /internal/identity/sign-in/{tenantId}`
(`core_authz::internal::sign_in`; `docs/ui-routes.md` → Sign-in data); a `magic-link` row is sent
like any method (sign-in data v1.3). A tenant with no row at all
answers `seeded: false` and logs `ERROR` `auth-methods.unseeded`.

## OIDC providers (p5/06)

`oidc-providers` is a config type keyed by `name` (immutable), read with `VIEW_SETUP`,
`MANAGE_USERS` or `MANAGE_CREDENTIALS` and written with `MANAGE_USERS`. `MANAGE_CREDENTIALS` reads
it because the reference guard reads a provider's `credential` on a credential's create and
delete: without it, a credentials manager who cannot see setup could no longer write a credential
(the hook-closure rule, spec p2/24). `VIEW_CREDENTIALS` alone, which Standard User holds, does not
read it. The row shows nothing the
`oidc-client` credential's own properties do not. `issuer`, `clientId`, `credential`, `linkRule` and
`emailTrust` are access attributes. A row is one external OpenID Provider: its `issuer`, this
tenant's `clientId` there, the `credential` (type `oidc-client`) that holds the client secret,
`scopes`, `linkRule` and `emailTrust`. The discovered fields (`discoveryStatus`, `discoveryError`,
`discoveredAt`, `authorizationEndpoint`, `tokenEndpoint`, `jwksUri`, `tokenEndpointAuthMethod`,
`idTokenSigningAlgs`, `issParameterSupported`) are system-maintained: only
`PlatformWriter::OIDC_DISCOVERY` writes them. The computed attribute `redirectUri`
(`kn_core::federation::RedirectUri`) is `{issuer base}/{slug}/federation/callback/{name}`, null
without an issuer base.

- `oidc-provider-rules` (`core_metadata::oidc_providers`) sorts `scopes`; checks `issuer` (an
  `https` URL with a host and no userinfo, query or fragment, stored as written:
  `OIDC_PROVIDER_ISSUER_INVALID`), `clientId` (no control character:
  `OIDC_PROVIDER_CLIENT_ID_INVALID`), `scopes` (`oidc-provider-scopes.v1`, holding `openid`:
  `OIDC_PROVIDER_SCOPE_OPENID`) and the credential's type (`OIDC_PROVIDER_CREDENTIAL_TYPE`), each
  `400`; and `409 OIDC_PROVIDER_DUPLICATE_ISSUER` (`meta.existing`) for a second row with the same
  issuer (migration `0097`'s unique index is the backstop). An issuer change clears the discovered
  fields and sets `discoveryStatus` `pending`, so the row is not ready until a discovery of the new
  issuer succeeds.
- `oidc-discovery` (`kn_core::federation`, an effect) enqueues the queue job
  `core.oidc-discovery` (`{providerId, issuer}`) in the write's transaction on a create and on an
  issuer change. The job fetches `{issuer}/.well-known/openid-configuration` through `kn-egress`
  with the `net.egress.*` policy (`federation.discovery.timeout-ms`, `federation.discovery.max-bytes`),
  outside any transaction, judges it (`issuer` byte for byte, `https` endpoints, `code` in
  `response_types_supported`, `S256` when the document lists methods, the signing algorithms met
  with `RS256`, `PS256`, `ES256`, `client_secret_basic` then `client_secret_post`), and writes the
  result as `OIDC_DISCOVERY` only while the row's issuer is still the one it fetched (else it counts
  `stale` and drops it). A failure writes `discoveryStatus: error` and the code and keeps the last
  good endpoints; `UNREACHABLE`, `TIMEOUT` and a `5xx` retry (3 attempts, 5 s backoff). Counter:
  `kn.identity.oidc_discoveries{outcome}`.
- `POST /{slug}/api/oidc-provider-discoveries` (`kn_core::federation`) asks for a discovery again:
  the caller needs read and update access to the named row; a second request within
  `federation.discovery.min-interval-seconds` is `429 OIDC_DISCOVERY_TOO_SOON` with `Retry-After`
  (the cooldown lives in `oidc_provider_state`). The answer is `202` with `data: null` and
  `meta.discoveryStatus: "pending"`.

An `oidc` `auth-methods` row names a provider (`AUTH_METHOD_PROVIDER_REQUIRED` without one); a
provider a method names, the credential a provider names and a profile a method's `profiles` names
cannot be deleted (the reference guard's `409 IN_USE`; `profiles`' names are `by: key` references
of `auth-method-profiles.v1`). `auth-methods.profiles` (1–100 names, sorted, each an existing
profile: `AUTH_METHOD_PROFILE_UNKNOWN`) limits a method to those profiles. The lockout guard counts a method as usable only when it is enabled for `INTERNAL`, its
provider (if any) is ready and its credential is active with a secret, and its `profiles` (if any)
names a profile holding `MANAGE_USERS` that an `ACTIVE` `INTERNAL` user holds. It runs on every
write of `auth-methods`, `oidc-providers`, `credentials`, `profiles`, `profile-system-permissions`,
`permissions` and `users` (`auth_methods::guard`), strictly when `auth-methods` is written and
only for a seeded tenant otherwise; migration `0097`'s deferred triggers on those tables are the
backstop.

### Provisioning (p5/07)

`oidc-providers.provisioning` (`oidc-provider-provisioning.v1`, an access attribute; null by
default) lets a provider's federated first sign-in create the user, and its later sign-ins reapply
the profile and attributes: `create`, `reapply`, `status` (`ACTIVE` default, or
`PENDING_ACTIVATION`), `emailDomains` (required with `create`; exact lower-case domains, sorted),
`require` (conditions `{claim, oneOf}`), `profile` (`rules`: the first `{claim, oneOf, profile}`
whose claim holds one of the values; else `default`) and `attributes` (the closed set `firstName`,
`lastName`, `locale`, `timezone`, each an RFC 6901 pointer into the ID token's claims; default
`firstName` `/given_name`, `lastName` `/family_name`). `oidc-provider-rules` refuses a malformed
value and `400 OIDC_PROVIDER_PROVISIONING_DOMAINS` for `create` without domains; every profile a
rule or the default names is a `by: key` reference (G2 keeps it), and a service principal,
delegation or system `Guest` profile is `400 OIDC_PROVIDER_PROFILE_NOT_ASSIGNABLE`.

kn-identity sends the verified identity and the named claims to
`POST /internal/tenants/{tenantId}/federated-users` (`kn_core::federation::provision`;
kn-protocol `openapi/internal/federated-users.yaml`), behind `KN_INTERNAL_TOKEN`, the body capped
by `federation.provisioning.max-request-bytes`. Core evaluates its own row in one `TenantTx`: the
tenant `ACTIVE` (`404 TENANT_NOT_FOUND`), a ready provider with this issuer that an enabled `oidc`
method names (`404 PROVIDER_NOT_FOUND`), the mode on (`409 PROVISIONING_OFF`); a create checks
the domain and the conditions (`PROVISIONING_DOMAIN`, `PROVISIONING_CONDITION` with `meta.claim`),
then, under a transaction lock on the identity, answers the user its receipt names (`existing`,
never a `SERVICE` or `ANONYMIZED` user), refuses an email any user has
(`PROVISIONING_EMAIL_TAKEN`), or creates the user and the receipt (`created`); a reapply refuses a
user not `ACTIVE`, a `SERVICE` user or a platform-admin grant holder (`PROVISIONING_USER`), then
the conditions, `PROVISIONING_UNMAPPED` with no profile, and writes only what differs (`updated`,
`unchanged`). A claim value that is not a string of 1–1024 characters or an array of 1–500 such
strings is absent, and an attribute value the users fields would refuse is skipped (named in the
audit entry). Every write runs the `users` pipeline as `PlatformWriter::FEDERATION` (scope:
`users`), so the quota (`409 QUOTA_EXCEEDED`), the lockout guard (`409 AUTH_METHODS_LOCKOUT`), the
record event and the principal invalidation apply; another refusal is `409 PROVISIONING_INVALID`
with `meta.pointer`. Audited `federated-user.provisioned` and `federated-user.remapped` (actor
`system`, no claim, email, name or subject hash). Counter `kn.core.federated_users{mode,outcome}`.
The receipt table `federated_user_receipt` (migration `0098`) keys the identity by issuer and the
SHA-256 of `sub`; a user's anonymization deletes its receipts.

kn-identity reads the client secret through the capability `identity.oidc-client`
(`docs/vault.md`) and a provider's sign-in data through the `oidc` member of each `oidc` method in
`GET /internal/identity/sign-in/{tenantId}` (`docs/ui-routes.md` → Sign-in data).

### Providers and methods at a node (p9/09)

`oidc-providers.orgNodeId` and `auth-methods.orgNodeId` (R12) bind a provider and its methods to
one org node: never the root (`400 orgNodeIsRoot`), immutable, a method's node equal to its
provider's (`400 methodNodeMismatch`), and a name unique in the tenant across nodes (`409
CONFLICT` with `meta.id`). A node-bound row is its node's data (`nodeField`): never in a config
tree, an export, a plan or a sandbox copy, and a node that one names is not deleted (`409 IN_USE`,
`meta.dependants` at `/orgNodeId`). The lockout guard counts only tenant-wide methods (R13).

A node-bound provider's `provisioning` takes no `emailDomains` (`notApplicable`): it speaks for
the `ACTIVE` `org-node-email-domains` of its node's subtree (R15). It needs `ceiling`, a profile
name (`400 OIDC_PROVIDER_CEILING_REQUIRED`), and every profile a rule or the default maps must pass
spec p9/07 R6 against it (`400 OIDC_PROVIDER_PROFILE_ABOVE_CEILING`, `meta.reason`); a tenant-wide
provider's `ceiling` is `notApplicable`. JIT provisioning (`federation::provision::node`) needs
the email's domain `ACTIVE` at the provider's node or below (`409
PROVISIONING_DOMAIN_NOT_VERIFIED`), creates the user with no root assignment and one `ACTIVE`
`org-assignments` row at the email domain's node, reapplies only that assignment's profile and
the attributes only when every live assignment lies in the provider's subtree, and judges the
profile against the ceiling at every write (`409 PROVISIONING_CEILING`, `meta.reason`). The
answer and the audit entry name `orgNode` and `assignment`.

The node-scoped identity keys (`identity.sign-in.allowed-methods`, `identity.mfa.required` and the
six password keys that take `org-node`) combine along a node's path by their definition's
`combine` (R24): a child only tightens. A method a node value of `allowed-methods` names is a
restricting reference (`409 IN_USE`). Core answers kn-identity each live assignment's
`orgNodePath` and combined `signInPolicy` in the user lookup, and sign-in data v1.6 carries each
method's `id` and `orgNodeId`, a node-bound method's `oidc.emailDomains`, `discoveryPath`,
`homeRealmForm` and `homeRealm` (R20–R25).

## Connected apps (p5/08)

`connected-apps` is a config type keyed by `name` (`clientType` immutable; `type` is a JSON:API
member), read and written with `MANAGE_CONNECTED_APPS` (setup grade, `serviceGrantable: false`). `clientType`, `grantTypes`,
`redirectUris`, `scopes`, `active` and `permissions` are access attributes. `clientId` and
`principalId` are system-maintained: a write that names them is `400 systemMaintained`, and they
are outside the item form, so each environment an app is applied to gets its own `clientId`. The
item never holds a secret: kn-identity keeps each secret's verifier (`I/connected-app-secrets`).

- `connected-app-client-id` (core-identity-data) sets `clientId` at create: `kca_` and 26
  lower-case Crockford base32 characters of 128 random bits, unique across the platform.
- `connected-app-rules` (core-identity-data) checks the `JSON` attributes against kn-protocol's
  `schemas/identity/connected-app-*.v1` and the combinations that cannot work (`PUBLIC_CLIENT_CREDENTIALS`,
  `REFRESH_NEEDS_CODE`, `REDIRECT_URIS`, `MACHINE_NEEDS_API`, `OIDC_SCOPE_NEEDS_CODE`,
  `PERMISSIONS_NEED_MACHINE`, `API_ACCESS_IMPLIED`), each `400` at its pointer.
- `signsDocuments` (kn-dev spec p6/17 R18, default `false`) lets the app's sessions review and sign forms. It needs `firstParty`
  (`400 SIGNS_DOCUMENTS_NEEDS_FIRST_PARTY`), and turning it on widens the app, so it needs an `oidc` session.
- `connected-app-session` (core-authz, stage 1a) refuses a user's create, a change of `clientType`,
  `grantTypes`, `redirectUris`, `scopes` or `permissions`, and `active: true` on an inactive app
  without an `oidc` session: `403 CONNECTED_APP_NEEDS_SESSION`, under an apply too, whatever
  `config.apply.destructive-by-pat` says. `active: false` and a rename admit a PAT:
  `pat-consent` leaves an app's create and update to this hook, and keeps its delete.
- `connected-app-grants` (core-modules) checks a changed `permissions` with the module grant rules
  (`PERMISSION_UNKNOWN`, `PERMISSION_NOT_GRANTABLE`, `SYSTEM_COLLECTION_WRITE`,
  `COLLECTION_UNKNOWN`, `FIELD_UNKNOWN`) and bounds a user's write by the writer's own access:
  `403 CONSENT_EXCEEDS_CALLER` with `meta.grant` for each grant the write adds that the writer
  does not hold.
- `connected-app-principal` (core-modules, stage 9a and a delete guard) runs the app principal:
  the first `client_credentials` creates a `SERVICE` user on the service profile
  `connected-app-<id>` (grants `permissions` and `API_ACCESS`) and stores its id as `principalId`
  in the same write; a `permissions` change replaces its grants, a name change renames it,
  `active` with `client_credentials` resumes it and anything else suspends it; the delete retires
  it. Every write is `PlatformWriter::CONNECTED_APPS`'s, audited `connected-app-principal.*`.
  Only that writer writes such a principal, its profile and its grants
  (`403 MANAGED_BY_CONNECTED_APP` for anyone else).
- `connected-app-grant-prune` (core-modules, a delete guard of `collections` and `fields`)
  removes the entries naming the deleted row from every app's `permissions`, as
  `CONNECTED_APPS`, so each app's history records it.

kn-identity reads apps through `GET /internal/connected-apps` and
`GET /internal/connected-apps/{tenantId}/{appId}?caller=` (kn-core `connected_apps`), which never
answer a secret or `permissions`; the one-row read answers `callerCovers` for the secret mint.

### Portal fields (p5/11)

Four attributes serve the headless portal (kn-dev spec p5/11): `signInLinks` and `selfSignup`
(booleans, default `false`), `signupProfile` (a profile name; null is `Portal User`) and
`initiateLoginUri` (OIDC Registration's `initiate_login_uri`). All four are access attributes.

- `connected-app-rules` adds `SIGN_IN_LINKS_NEED_CODE` (links without `authorization_code`),
  `SIGN_IN_LINKS_NEED_WEB_REDIRECT` (no `https` or loopback-`http` redirect URI, or one whose
  query holds `code`, `state` or `iss`), both at `signInLinks`; `SIGNUP_NEEDS_SIGN_IN_LINKS` at
  `selfSignup`; `SIGNUP_PROFILE_NEEDS_SIGNUP` at `signupProfile`; `INITIATE_LOGIN_URI` (not
  `https` or loopback `http`, a fragment, userinfo, or no redirect URI's origin); and, read in the
  write's transaction, `SIGNUP_PROFILE_INVALID`: a named profile that is missing, a service
  profile, or holds a setup-grade permission.
- `connected-app-session` counts naming `signupProfile` or `initiateLoginUri`, and turning
  `signInLinks` or `selfSignup` on, as widening: `403 CONNECTED_APP_NEEDS_SESSION` without an
  `oidc` session. Turning them off admits a PAT.
- `signup-profiles` (core-authz) keeps a signup profile below setup grade: a setup-grade grant on
  the profile an active self-signup app signs users up to is `409 PROFILE_USED_BY_SIGNUP`, and its
  delete `409 PROFILE_IN_USE`, each with `meta.connectedApp`. A rename is not guarded: the app's
  signup then answers `PORTAL_SIGNUP_OFF` until its `signupProfile` is fixed.
- The internal row (`connected-app.v1` 1.1) adds `signInLinks`, `selfSignup`, `signupProfileId`,
  `signupProfile` (the effective name) and `initiateLoginUri`.
- kn-identity's signups go through `POST /internal/tenants/{tenantId}/portal-signups`,
  `…/{userId}/activation` and `…/expired` (kn-core `internal::portal_signups`, kn-protocol
  `openapi/internal/portal-signups.yaml`): a `Kn-System-Call` with `sub` `kn-identity`, written as
  `PlatformWriter::PORTAL_SIGNUP` (scope `users`; it holds `emailVerifiedAt` and
  `signupPendingUntil`, and runs quota stage 8b). `quota.max-portal-users` names
  `expires: signupPendingUntil`, so an expired signup holds no seat.

## Picklists (p2/15)

`fields.picklist` contains ordered local values or a tenant natural-key `global` source.
`global-picklists` uses the generic config pipeline, permissions, history, outbox and graph;
its deletion is restricted while a field refers to it. Options validate exact unique machine
values, Unicode scalar lengths and presentation colors. Defaults are `fields.defaultValue`
(`default` in collection definitions), validated against active options. Config edits validate
controllers, acyclic chains and all mapping references without scanning tenant records.

Controller references use `within: {attribute: "collectionId"}`. Graph traversal composes the
resolved owning collection key with the controller field name, never splitting keys. Global
ConfigChanged deliveries reload the tenant's immutable user-definition snapshot, including
resolved options. Every record write sees one source snapshot; metadata never mutates that
registry outside ConfigChanged handlers.

The pipeline validates exact membership and retirement against the locked record. Updates
may retain their own inactive selections. Dependencies check the final merged pair when either
value changes, so a controller-only invalid change fails before storage/history/outbox. Unrelated
PATCH leaves historical invalid pairs alone. Multi values use native text arrays and preserve
order; no JSON/semicolon serialization. Query operators share `core_catalogs::filter` with
generated field metadata and support exact element, any/all membership and ordered equality.

## Lifecycles (p10/01)

`lifecycles` is a config type keyed `name`, one item per state machine: it binds a restricted
single-valued `PICKLIST` field of a user collection (`collection`, `field`, both immutable) to
`states` and named `transitions` (`from`, `to`, `guard`, `guardMessage`, `permission`, `reason`,
`effectiveDate`, `inputs`, `set`, `approvalOnly`). The whole graph is one item: it is checked on
save (every state an option and every active option a state, every state reachable from
`initialState` or a `createStates` entry, no transition out of a final state, no self-transition,
each guard compiled as a validation rule's condition with `PRIORVALUE` and `ISCHANGED`) and a
failure leaves the stored item unchanged. It belongs to its collection's definition
(`core_storage::definition` loads the active lifecycles with the definition, `Collection::lifecycles`),
so it changes with `ConfigChanged` deliveries only and every write bumps the definition version.

While a lifecycle is active the pipeline's **stage 4b** (`core_metadata::lifecycles::managed`)
refuses every write that changes the field, from any actor but a platform writer other than the
approvals writer: `400 transitionManaged`. A create without the field takes `initialState`
(`lifecycles::initial`) and writes the stage trail's first row (`lifecycles::created`). The one
writer is `lifecycles::fire`, called by `Engine::transition` for `POST /api/record-transitions`
(`Op::Transition` in core-api) and by the flow tool `record.transition`: one `update_if` whose
precondition is the route's stale-write check, then `admit` (state, permission held explicitly,
`reason`, `effectiveDate`, `inputs`), the guard at stage 8a (`LifecycleHook`, with the stored record
as `PRIORVALUE`'s before image), the `record_transition` row and the `record.transitioned` event,
all in the write's transaction. `record-transitions` is a read-only system `log` collection: the
engine writes its rows by SQL, a `PATCH`, `DELETE` or `POST` through the generic routes is refused.
Writing, relaxing or deactivating a lifecycle writes the audit event `lifecycle.changed`. The
limits are the `lifecycles.*` settings. A seal rule (p2/47) is judged first and never relaxed.
