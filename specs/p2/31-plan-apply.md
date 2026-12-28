# P2.31 — Plan and apply

> **Status:** 🟡 Built in kn-protocol, kn-core, kn-identity, kn-edge and kn-dev (§10). A7 (a 10 000-step
> apply inside the deadline) was dropped (Craig, 2026-12-24). Security-relevant: apply changes a tenant's live
> configuration and runs destructive DDL. Reviews: [§9](#9-independent-review).
> **Repos:** kn-core, kn-sdk-rust, kn-protocol, kn-dev, kn-identity, kn-edge (`guard` in their setting packages) · **Extractor session:** spec extractor
> for slices 31, 36, 37, 2026-11-06 · **Implementer session:** p2/31 session of 2026-11-07; not the extractor.
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505`. Trust the code at
> that SHA over any doc.
> **Audited Next sources (origin/main, 2026-11-06):** kn-core `c30839a`, kn-sdk-rust `946226d`,
> kn-protocol `16ebb01`, kn-edge `3613015`.
>
> **Amended by kn-dev spec p5/15** (kn-mcp config tools): R11, a `merge` plan's visibility rule covers the types it names, its steps and their cascades, not every in-tree type (C11); R49, every `unwritable` entry and `ITEM_NOT_WRITABLE` `meta.items[]` entry carries a `reason`, and an apply checks writability before destructive consent (C8); R32 and R50, a delegated caller's destructive apply needs a live approval its own user made in a session, `config.apply.destructive-by-pat` never covers it, and a delegated deactivation of a flow or scheduled job is destructive (C9, C10). `config_apply` records `actor_via_id` (C9).

Reference paths: `W/` = `kelta-worker/src/main/java/io/kelta/worker/`, `PIS` =
`W/service/PackageImportService.java`, `PS` = `W/service/PackageService.java`, `PC` =
`W/controller/PackageController.java`, `MC` = `W/controller/MigrationController.java`, `MES` =
`W/service/MigrationExecutionService.java`, `CVS` = `W/service/CollectionVersionService.java`,
`CLI` = `kelta-web/packages/cli/src/commands/metadata.ts`, `LS` =
`W/service/PageLayoutTreeService.java`.

## 1. Scope

Inventory rows: `core.storage.schema-migrations` (the migration planner's job), and the preview
and import parts of `core.tenancy.packages`, the deployment plan of
`core.metadata.dependency-graph` and the idempotent apply of `core.ui-meta.layout-tree-api`.

One engine compares a config tree (spec p2/20) with a tenant's live configuration, lists what
would change in dependency order, and applies that list in one transaction through the same
pipeline as the UI. It serves `POST /api/admin/config/plans`, `POST /api/admin/config/applies`,
`GET /api/admin/config/applies`, `kn config plan` and `kn config apply`. It records every apply.
Moved suites: `acceptance/config/` (plan, apply, the round trip for every config type).

Not here: bundles, seed records and the packages page (36); the git workflow and "managed by
git" (37). Both use this engine and add no second one.

### What exists today

- The strict export builder, the path, overlay and sidecar codec, and `kn config export` are
  specified by p2/20 and are not in kn-core yet. The wire contract is merged (kn-protocol
  `schemas/config/config-export.v1.schema.json`, `openapi/core/config-exports.yaml`).
- kn-db has the export snapshot and writer guards (`kn-db/src/export_snapshot.rs`,
  `SecurityPreparationAuthority::begin_with_export_guards`).
- `core_metadata::graph` gives `order`, `deferred`, `cascade_set` and `restricting`;
  `config::KeyCache::find_by_key` resolves a natural key to a row; `config::load` gives a
  `Snapshot` of every item with its provenance.
- `core_storage::plan` is pure: definition change to `kn_db::DdlOp`. `engine::apply` runs DDL
  inside the write's `TenantTx`, under the tenant's DDL advisory lock.
- `Pipeline::create`, `update`, `delete` run stages 1–12 in a caller's transaction, and
  `collections::define` already writes a collection, its fields and its table in one transaction.

## 2. Behavior to keep

The jobs are the reference's. The rules are how Kelta Next does them. "Next" in the third column
names the Next authority a rule comes from.

### Input

| # | Rule | Reference / Next |
|---|---|---|
| R1 | Plan and apply take a **tree**: `files: [{path, content}]`, plus `environment` and `mode`. A tree is **sealed** when it holds `config-tree.json`: the manifest, hashes, inventory and annotation plan are then checked exactly as p2/20 requires, and any mismatch refuses the tree. A tree is **authored** when it has no manifest: the engine derives the inventory from the item files and the annotation plan from the target's type schemas, never from the files. A `$knEnv` or `$knFile` object at a position the schema does not annotate is a literal under p2/20's literal-marker rule, so it cannot pull an overlay value into a reviewed base. The seal is integrity, not authority: anyone who can send a tree can drop its manifest and send an authored one, which is why consent rests on the plan (R18, R32), not on the form. A sealed tree holds only the overlays its manifest lists; another environment's plan needs that environment's export or an authored tree. | PC:135-176 upload; Next p2/20 annex §4. Authored form: spec p2/37 D1. Items form (`items`, `deletes` in place of `files`; always `merge`): spec p5/20 C1–C4 |
| R2 | `mode` is `full` or `merge`. A sealed tree's mode comes from its selection: no roots and no excluded types is `full`, anything else is `merge`; a `mode` that disagrees is `400 INVALID_PAYLOAD`. An authored tree must name its mode. A bundle request is always `merge`, whatever its sealed selection derives (p2/36 R5). A `full` tree with no item file is `422 TREE_EMPTY`, so an empty directory cannot plan the deletion of a tenant. | Next |
| R3 | Only the file representation is parsed before admission. Paths are checked with p2/20's rules: canonical spelling, no traversal, no case-fold or file-versus-directory collision. Every file is an item, a sidecar, an overlay or the manifest; anything else refuses the tree (`422 TREE_INVALID`, each problem on `/data/attributes/files/<n>`). An unknown type is an error, never skipped. | Reference bug: unknown types silently dropped, PIS:226-243 |
| R4 | One overlay is used: `environments/e~<environment>.json`. Each `$knEnv` placeholder needs one overlay entry and each entry one placeholder, else `422 OVERLAY_MISMATCH`, naming type, key and pointer. An authored item with a literal value at an `x-kn-env` position is `422 ENV_VALUE_IN_BASE`: environment values live only in overlays. | Next p2/20 R6, hydration rules |
| R5 | Hydration is p2/20's: placeholders, sidecars, then validation against the target's type schema. In an authored tree a plain string at an `x-kn-sidecar` position is accepted as the value; a `$knFile` placeholder must name the path the tuple derives, else `422 TREE_INVALID`. | Next p2/20 annex §4 |
| R6 | The key in an item file's path must equal the natural key computed from its content (`natural_key`), else `422 TREE_INVALID`. Two files with one key cannot exist. | Next p2/08 K1 |
| R7 | A file of a `readOnly` type, or of an item that would be personal or platform-owned, is `422 ITEM_NOT_WRITABLE`. Phase 2's read-only types are `permissions`, `components`, `event-types`, `ui-routes` and `ui-setup-categories`, read from the schema, never listed in code. Their rows are never `inTree` (p2/08, amended 2026-11-16), so an exported tree never names one. | Next p2/08 Tree membership; `core_metadata::provenance::in_tree` |
| R8 | A reference resolves to an item of the tree or to an item of the target (an unedited package row counts). A target with neither is `422 REFERENCE_UNRESOLVED`, before anything is written. A sealed tree's `externalRequirements` are checked the same way. | PIS:798-807 resolves by natural key, but one failure there fails only that item |
| R9 | Secrets never enter a tree. A value in a `secret` position cannot occur: P10 refuses a server-only field on a config type. Vault credentials are referenced by name and are checked as references (R8) once the `credentials` type exists (Phase 3). | Reference has no redaction, PS:618-625; Next p2/20 R7 |

### Plan

| # | Rule | Reference / Next |
|---|---|---|
| R10 | A plan writes nothing: no row, no history, no outbox, no cache change, and it holds no write lock. It reads under p2/20's snapshot program (`ExportSnapshotAuthority`, read-only repeatable read), with the same limits and R11's plan admission, which drops `CUSTOMIZE_APPLICATION` from p2/20's program. Hydration and schema validation run inside that program, under the guards, never against the live registry (→ R30). | Reference bug 14: previews wrote export rows, PS:95-97 |
| R11 | Plan admission is current, active, non-portal `VIEW_SETUP`, and apply and approval add `CUSTOMIZE_APPLICATION`, so a read-only credential can plan and cannot apply. This is a decided difference from export: a plan of a near-empty tree discloses what export gates, but no more than the `VIEW_SETUP` config read API already serves. Both also need p2/20's underlying read, exposure and field authority over every item the plan compares. That underlying read is real: `readPermission` of the three grant types is `VIEW_ALL_DATA`, `MODIFY_ALL_DATA` or `MANAGE_USERS`, so a whole-tree plan needs one of those too, and an apply that writes grants needs `MANAGE_USERS` or `MODIFY_ALL_DATA`. When complete target content cannot be disclosed, the whole plan is refused (`403 EXPORT_INCOMPLETE_VISIBILITY`): a hidden row must never read as a delete. | PC:52-65; Next p2/20 R8, Q1 |
| R12 | Comparison is by `(type, natural key)`, on the canonical item form. Each attribute of the desired item is resolved by its class, read from the schema: a **field default** is written explicitly when omitted, on create and update alike, since stage 6 applies defaults only on create; a **hook-filled** attribute (`x-kn-filled`, such as `fields.fieldOrder`, which a defaults hook sets) keeps the stored value when omitted; any other omitted attribute is null. Aliases are normalized first, as normalize hooks do. So an authored file that omits a default or a hook-filled value does not produce a permanent update. Ids are never compared. | LS:28-32 match by key; Next p2/08 |
| R13 | A plan's steps have one action each. `create`: not in the target. `update`: in the target, item forms differ, no replace-on-change attribute changed. `replace`: a replace-on-change attribute changed (R16). `delete`: `full` only, an in-tree tenant item the tree lacks (a bundle upgrade adds its own deletes, p2/36 R7; an items request's named `deletes` are deletes in `merge`, spec p5/20 C3). `reset`: `full` only, a package row the tenant modified and the tree lacks, returned to its packaged content. `keep`: no step. | Next. Reference never deletes, PIS, packages.md:109-110 |
| R14 | Unedited package rows, platform rows, rows of platform exposure and values of a `protected` setting definition are outside the comparison: no step names them in any mode, and they cannot cause `EXPORT_INCOMPLETE_VISIBILITY`. A tree item equal to an unedited package row is `keep`; a tree item that is a platform row, of platform exposure or a `protected` value is `422 ITEM_NOT_WRITABLE` (R7). `protected` and platform-exposure setting values are platform-managed, set by a platform admin: they are in no tree and no export, for any caller, so a raised `quota.*` or `query.cascade.max-records` never reads as a delete, never blocks a plan and never refuses an export. These values do not travel: a tenant moved between environments keeps the target's limits until a platform admin sets them, and a tree that needs a raised source quota can be refused at stage 8b. A bundle plan is the one exception: rows of that bundle's own `bundle:<name>` key are decided by provenance (p2/36 R6, R7). A G3 cascade from a tenant parent may still remove such a row; it is then a listed member of that step's cascade set (R20), never a step of its own. | Next p2/08 Tree membership |
| R15 | `update` replaces, by R12's classes. An attribute the file omits is cleared to null or its field default. So a tree can clear a value. | Reference bug 9: overwrite could not clear, PIS:1522-1525 |
| R16 | A `replace` is decided by data: an attribute that declares `x-kn-replace-on-change`, or `x-kn-immutable`, differs after normalization (→ C9). The plan is the only reader of the new annotation; stage 5 and the hooks are unchanged. A `replace` expands to its cascade set: a member the tree holds becomes its own `replace`, deleted with the parent and recreated after it, so a field's `HIDDEN` grant cannot vanish and leave the new field `VISIBLE` by default. In `full`, a tenant member the tree lacks is a listed delete. In `merge`, or when the member is a package row the tree cannot hold (R14), such a member refuses the plan (`409 IN_USE`, `meta.dependants`), so a bundle's `HIDDEN` grant is never lost by a replace. A `replace` whose old or new DDL has a shared `public` target is refused (`409 REPLACE_PUBLIC_REFERENCE`): its column cannot be dropped late and re-added early under one name, so the author deletes in one apply and creates in the next. The same refusal covers any plan whose create reuses the column of a delete with a `public` target, detected from the pre-state field, since `DdlOp::DropColumn` names no target. Inside step 7, drops run before adds, and drops follow the removal order (R17). A replace of a package row leaves a tenant row; its provenance is dropped as in R42. A rename is a `delete` and a `create`: natural keys have no rename. A rename the delete guards refuse, such as a profile users hold, is staged by hand: create the new item, move the holders, delete the old one in a later apply. Deferred edges never include a replace-on-change attribute, and a deferred edge is deferred as a whole attribute, arrays included; a cycle through such an attribute is `REFERENCE_CYCLE`. | `core_metadata::fields` C9 |
| R17 | Step order: (1) surviving items' deferred references to anything being removed are set to their desired value or null; (2) **early removals**: `replace` deletes, and delete roots that nothing outside the removed set still restricts after (1), so a swap at a quota and a rename onto the same column work; (3) creates and updates in `Graph::order` over the desired graph with deferred edges left out, each type after the types its collection's `applyAfter` names (p2/08 → Definition keys added), so an item is written after everything its save reads; (4) the deferred edges set; (5) `reset`s; (6) **late removals**: delete roots an update had to release first; (7) public-target DDL (R30). A `DropTable` whose table a step 7 drop still references joins step 7, closed transitively, since a table cannot drop while a foreign key points at it. **Removal order**, one rule for steps 2, 6 and 7: contract each delete root with its cascade set; root A precedes root B when a member of A has a reference to a member of B; ties fall back to reverse `Graph::order`. A `replace` delete counts as a root, and a root after a late root in this order is late too. `Graph::order` alone cannot order them, since two collections are linked only through a field. A cycle among contracted roots (`accounts.primary_contact` and `contacts.account`; a self-reference is not one) has no such order, so the smallest referencing field by key in it that its own collection's `displayFieldId` and `uniqueConstraints` do not name, after clearing them if all are named, becomes a delete root of its own, run first as `Actor::User` so its `DropColumn` fires, until the roots are acyclic. Only cascade roots are deleted: a member G3 removes has no delete step, so a collection's fields are not deleted ahead of it. A required reference cycle in the desired graph is `422 REFERENCE_CYCLE`. | Next p2/08 Handoffs; PIS:84-88 fixed type order; PIS:245-247 passes |
| R18 | Every `DdlOp` of a step is listed in its `ddl`, from `core_storage::plan`. **Destructive** means the step loses tenant state: every `delete` of any item, every `reset`, every `replace`, every cascade member, every step holding a `DropTable` or `DropColumn`, every step in the `access` section (which leaves out grants on a profile, collection or field the same plan creates), every step on a guard setting (R49), every step that changes a credential's `x-kn-secret-binding` property (spec p3/05 C7), every step that creates an `egress-hosts` item or changes its `host` or `port` (kn-dev spec p6/10 C15: it opens a destination), and `selfLockout`, whatever the row count. So access, as schemas and setting definitions declare it, cannot change without consent, by update or by create. A plan of other creates and updates is the only plan that applies without consent. `count` of affected records is shown for information only and never changes the flag. A step whose DDL touches a shared `public` table is also flagged `sharedLock` (R30). | MC:121-147, no confirm token in the reference; CVS:197-220 risks |
| R19 | A `delete` or `replace` is judged against the **desired** graph: it is refused `409 IN_USE`, with `meta.dependants`, only when a restricting dependant survives the plan still pointing at it. A tree that repoints `displayFieldId` and deletes the old field is legal. A `replace` whose target keeps any restricting dependant is refused the same way, since its delete runs before the creates. The author removes the reference in one apply and replaces in the next. | Next p2/08 G2 |
| R20 | A plan lists the cascade set of each `delete` and `replace` (G3), so nothing is removed that the plan does not show. | Next p2/08 G3 |
| R21 | The plan has an `access` section: every step of any action, and every cascade member, on an item of a type whose schema carries `x-kn-grants: true` (the three `profile-*-permissions` types, seeded in their definitions), or that changes against the stored row an attribute declaring `x-kn-access` (`collections.ownerScope`, `ownerScopeReads`, `ownerField`), as the access added, removed or changed. A create at the attribute's default is no change, so a new collection is not an access step, and a grant on a profile, collection or field the same plan creates is left out: it exposes nothing that exists. Removal of a `HIDDEN` or restricting row reads as a widening. No SMT analysis. | README Cut or merged; Q5 |
| R22 | A plan that would remove from the caller's own profile any permission apply's admission rests on (`API_ACCESS`, `VIEW_SETUP`, `CUSTOMIZE_APPLICATION`, the grant types' read and write permissions, read from their definitions) is flagged `selfLockout` and is destructive. Profiles have no active flag, so deactivation is not a case. The last-administrator rule is enforced at apply by the mixed `UserWritePlan` (§7): today's `check_security_commit` does nothing without a prepared plan, and the only plan forbids `collections` and `fields` writes. | Next; rule 3 pitfall of a lost admin. LAST_ADMIN still refuses at apply |
| R23 | A `reset` that cannot run is listed in `blocked`, an apply of the plan is refused (`409 PLAN_BLOCKED`), and the fix is to keep the item in the tree. Two cases: a `bundle:<name>` row, whose packaged content this binary does not hold; and an `ADOPTED` row, which the package never writes (`provenance.rs`), so no packaged content owns it. `Item` gains `ownership`. Core and module `CREATED` rows reset from the embedded packages. | Next |
| R24 | `plan.digest` is SHA-256 over domain `kn-config-plan\0v1\0` and the canonical compact JSON of `{tenantId, treeDigest, baseDigest, environment, mode, touchesAdministrators, steps}`. A step holds action, type, key, the hash of its desired item form, its `destructive`, `blocked` and `sharedLock` flags, and the hashes of its `ddl` and cascade set, with no displayed values. A bundle plan adds `bundleDigest`, over the manifest and seed records (p2/36). `selfLockout` and `unwritable` depend on the caller, so they are outside the digest, and `destructive` here means R18 without `selfLockout`: a plan reports both for its own caller, and apply decides them afresh for the applying caller, refusing `409 DESTRUCTIVE_NOT_ALLOWED` or `422 ITEM_NOT_WRITABLE`. The apply response and `config-applies` name a `selfLockout` found there. `baseDigest` reads the unfiltered load, never the caller's visible view. So one digest serves a read-only plan credential and a separate apply credential. `treeDigest` is p2/20's framing over the files sent. `baseDigest` (domain `kn-config-base\0v1\0`) covers every non-personal item's `(type, key, provenance, modified, contentHash)`, every type's `schemaHash`, the resolved schema closure of schema-from sources (setting definitions included), and each `package_install` `(key, version, hash)`. `contentHash` here is the SHA-256 of the canonical item form, by natural key, not `provenance::content_hash`, which holds ids. Records are not covered: a record that appears between plan and apply cannot change a step, only a count. | Reference bug 24: `planId` was not a stored plan, MC:124-136 |
| R25 | A plan is not stored. The response is `200`, `config-plans`, id = digest, `Cache-Control: private, no-store`, no `Location`. The client keeps it and sends the tree back. | Next p2/20's operation-result form |
| R26 | Each change is `{pointer, before, after}` against the item form. A sidecar-sized value shows its SHA-256, not its text. Values are disclosed only to callers R11 admitted. | PS:343-383 preview; PIS:906-923 |
| R27 | An empty plan has `empty: true`. Drift is a non-empty `full` plan. | Reference `GET /api/environments/{id}/diff` was sandbox-only, SPS:328-370 |
| R28 | Plan is a preview, not a proof: stage 8 validators and data checks run only at apply. *Amended by kn-dev spec [p8/17](../p8/17-mcp-view-authoring.md) R9:* a plan runs the definition-only save checks of `metrics`, `ui-views`, `fields` and `validation-rules` (R9 of p8/17); every other stage 8 validator and every data check runs only at apply. A plan may succeed and its apply be refused, and every such refusal is atomic (R36). No plan text may claim otherwise. The reference did: "exactly as apply would". | Reference bug 7: "exactly as apply would", PIS:1350-1353 |

### Apply

| # | Rule | Reference / Next |
|---|---|---|
| R29 | An apply request is the tree, `environment`, `mode`, `planDigest`, `allowDestructive` (default false) and the plan's `touchesAdministrators` (R30). There is no apply without a plan digest. | Reference bug 24; ExternalModulePlanner.java:29-46 `planHash` consent |
| R30 | Apply is one coordinator, on one connection, one physical transaction, one deadline. Before any lock it filters on the caller's `VIEW_SETUP` and `CUSTOMIZE_APPLICATION`, so an unprivileged caller can take nothing, and it only parses: route body cap, JSON, path rules, file count. It then acquires in the universal order of p2/20: catalog guard `SHARE`, tenant guard `ACCESS EXCLUSIVE`, the p2/29 UI fence when built, the p2/17 metadata fence exclusive, then the administrator lock if and only if `touchesAdministrators`. That lock is one key for the whole platform, so a plan takes it only when a step writes a type in its footprint, read from the one predicate `store.rs` already uses, exported, not a second list. `connected-apps` is in that footprint: a machine app's save creates a `SERVICE` user, its profile and its grants (p5/08), so a plan that writes one takes the lock up front, and the apply declares those types with its own (`store::companion_writes`). The flag is in the digest and a request that lies fails R31 as `PLAN_STALE`; before taking the lock the coordinator confirms from hashes alone that a footprint item differs, so a false `true` cannot hold it through hydration. Such an apply runs under `config.apply.admin-deadline-seconds` (30). A tree too large for that applies its profiles in one `merge` tree and the rest in another. Admission and the pinned principal are decided under those locks, as `begin_write` does, with `authz_revision` equal to the stamp, else `503`: a caller demoted during the wait does not apply. It narrows with `narrow_for_apply`, the one narrowing that keeps DDL, takes the tenant's DDL lock through `TenantTx::ddl`, and only then hydrates and validates: schema-from sources are read under the guards, never from the registry. The footprint is fixed before the first lock and never grows. DDL that references or drops a reference to a shared `public` table runs last, after R37 and `check_security_commit` and immediately before commit, under a platform advisory lock and `config.apply.public-ddl-lock-timeout-ms` (2000): a timeout rolls the apply back with `503 SCHEMA_BUSY`, so a long apply never holds a shared table while it works and two applies cannot deadlock on one. The plan decides membership from the pre-state `column_plans` of a collection and its cascade members, since `DropTable` names no target and audit rows carry a `referenceTarget` but no foreign key; every `PublicTable` target there counts, not only `platform_user`. A UI field write and `_define` do not take the platform lock, and any lock waiter still queues that table's readers for up to the timeout: the bound is the timeout, not zero. | Next p2/20 annex §2 writer table; `engine::lock` comment |
| R31 | Holding those locks, apply recomputes the plan in its own transaction and compares digests. A difference is `409 PLAN_STALE`, rolled back, with the new digest in `meta.currentPlanDigest`. Because every config writer takes the tenant guard, the plan cannot change between the check and the commit. | Reference bug 15, 24: approval not bound to content |
| R32 | A plan with a destructive step needs `allowDestructive: true`, else `409 DESTRUCTIVE_NOT_ALLOWED` with `meta.steps`, before any write. The digest binds the flags to exactly the listed steps (R24). A caller on a PAT (`amr=pat`) also needs a live approval of that digest (R50) or the tenant setting `config.apply.destructive-by-pat` to be true, default false, else `403 DESTRUCTIVE_NEEDS_SESSION` (→ Q1). A step on a guard setting needs a session or an approval even when that setting is true (R49). `amr` fails closed for `Actor::User`: a missing `amr` is treated as a PAT. The pipeline's `confirmed` is true only for steps the plan flagged and the caller allowed. | MC:121-147 had no confirm; `?confirmDestructive=true` C11, C12 |
| R33 | Writes go through `Pipeline::create`, `update`, `delete`, as `Actor::User`, with the caller's request evidence, so access, normalize, validator, quota, effect, history and event stages all run. No store call, no `Actor::Platform`, no hook skipped. Natural keys become ids through one key map and one graph held for the apply and updated per step: hooks G2 and G3 read them instead of a whole-tenant `config::load` per delete, and `KeyCache` is not rebuilt per write. Outside the pipeline only rows that are not items are written, in the same transaction: the `config-applies` row (R39), the approval's consumption (R50), and provenance: `provenance::record_reset` sets a reset row's `package_version` and takes `content_hash` from the row as written (`provenance::content_hash` holds ids, so a packaged value would not match), without which the row stays `modified` and the plan never empties; R42's drop; and p2/36 R9's stamps. Settings write check 4 (`may_write`) moves into a stage 1a access hook on `setting-values` (R49). | README Tenant config as code; Guiding rule 10 |
| R34 | Each write's history row has `change_source = 'APPLY'` and the apply's id, cascades included. The apply context rides on a `Pipeline` clone (`with_apply`, like `with_user_authorization`), so the fresh `Request`s of G3 and grant cleanup inherit it. It is never read from a request body. | README: history is the apply record; `Actor::change_source` |
| R35 | Each write enqueues its `ConfigChanged` through the outbox in the same transaction, and `authz-generations` bumps once. Registries change only in handlers. A handler that reloads a tenant coalesces a burst of events for that tenant; the event stays per row. After commit the engine echoes the receipts locally, as every other writer does. The response does not claim other pods have converged. | Rule 3, rule 8; p2/14 |
| R36 | Apply is atomic: any refusal, conflict, timeout or crash leaves the tenant as it was, DDL included. | Reference bugs 2, 3, 20: partial writes by design, PIS:68-71, MES:156-197 |
| R37 | Before commit, apply reads the live item form of every affected item in the same transaction, through `config::load`'s reader and not export's `in_tree` output: the guards hold every writer out. It compares each `create`, `update`, `replace` and `reset` step, and each plain `keep` the tree names, with its desired form by R12's classes, and checks each delete is gone. A provenance decision that keeps a differing row on purpose (`keep-modified`, `keep-deleted`, `adopt`) is skipped. The pass runs no disclosure check, and under `with_apply` `CedarPermission` decides on the principal pinned at admission, not `principal::read` in the transaction: admission was decided on the pre-state, so a consented `selfLockout` can commit with steps after it. A difference rolls back with `500 APPLY_NOT_CONVERGED`. So a cascade that removed something the tree still holds cannot pass. Then the pipeline's `check_security_commit` runs. | Next; reference "re-run converges" |
| R38 | An apply of an empty plan writes nothing, not even a `config-applies` row, emits nothing and answers `200` with `meta: {outcome: "no-changes"}`. A repeat of a finished apply is therefore harmless once it is re-planned. | ci/templates-install-check.sh:14-34 re-apply gives created 0 |
| R39 | An apply with a non-empty plan writes one row of the log collection `config-applies` in the same transaction: id, actor, environment, mode, tree digest, plan digest, base digest, outcome, counts per action, destructive count, request id, start and end. An admitted caller's refused apply writes the same row with `outcome: failed` and its error code, in a new transaction after the rollback; that write is best effort and a failure is logged. A caller refused at admission writes no row. No item values, no file contents. | BASE:1742-1756 `package_history`, with no actor, reference bug 13 |
| R40 | `GET /api/admin/config/applies` and `…/{id}` serve that log, newest first, paged, to `VIEW_SETUP`. | PC:67 |
| R41 | A second apply for the tenant waits for the tenant guard up to `config.apply.lock-timeout-ms`, then `503 SCHEMA_BUSY` with `Retry-After`, which needs a lock budget separate from the deadline (§7). It then fails `PLAN_STALE` and re-plans. A plan during an apply waits the same way. | Next p2/07 Q4 |
| R42 | A create of a key that has `KEEP_DELETED` provenance (the tenant deleted a package row) drops that provenance row in the same transaction: the row is the tenant's. | Next `provenance::decide` |
| R43 | A package row the tree does not mention, and a package row the source tenant deleted, are not represented. p2/20 has no tombstone, so an apply cannot delete such a row at the target. Plans do not show it. This closes p2/08's hand-off with "nothing". | Next p2/08 Handoffs |

### API, CLI, limits

| # | Rule | Reference / Next |
|---|---|---|
| R44 | Every route is JSON:API 1.1 with `x-kn-caller: admin`. Each has its own edge route with `maxBodyBytes` and `timeouts`, and core's body limit honours it (today only `core.api` `/api/**` exists, at 10 MiB). | Rule 2, rule 7, rule 8; `edge.request.max-body-bytes`, kn-edge `limits.rs` |
| R45 | Bounds are platform settings. The body cap `config.apply.max-request-bytes` (33554432), the lock budget `config.apply.lock-timeout-ms` (10000) and the deadline `config.apply.deadline-seconds` (120) are read from the registry before the transaction, since they bound the locks; over the body cap is `413`. The rest are read in the fixed program and checked while working, with no partial result: `config.apply.max-files` (40000), `config.apply.max-steps` (10000); over one is `422 APPLY_LIMIT_EXCEEDED`. A tree over `export.max-*` is refused, since it could not be exported back. The race A7 proves the step bound is reachable, because R33's shared map and graph keep the work linear in steps. | Next p2/20 annex §3. Reference had none |
| R46 | `kn config plan --base-url U --dir D --environment E [--mode M] [--out F] [--detailed-exitcode]` `kn config apply --base-url U --dir D --plan F [--allow-destructive]` and `kn config approve --base-url U --dir D --environment E --mode M --digest H` are API clients (`approve` signs a person in by code flow with PKCE on a loopback port, with the CLI client, and keeps the token in memory; the others take a token as follows): `KN_API_TOKEN` or a token file, no database or NATS values, finite deadline, response cap, token never in arguments or output. They send base files plus the selected overlay only, refuse symlinks and paths outside D, and write `--out` `0600` through a temporary file. | CLI:241-293; p2/20 R11, R12 |
| R47 | Exit codes: `0` success, `1` failure, `2` usage. With `--detailed-exitcode`, plan exits `3` for a non-empty plan. Any refused or partly unknown outcome is non-zero. Output is counts, actions and keys; `--show-values` adds changes. | Reference bug 5: exit 0 on partial failure, CLI:286-291 |
| R48 | Tenant isolation: the tenant comes from the URL and the verified assertion. Nothing in a tree can name a tenant. A foreign token is refused before the body is read. | Rule 4; PC:52-65 |
| R49 | Settings keep checks 2 and 4 on every path. `admin_sees` and `may_write` run in a stage 1a hook on `setting-values`, in core-authz, which holds the evidence, so apply, a bundle and the generic route answer alike. Whether a step is writable depends on the caller, so a plan reports it as `unwritable`, outside the digest, and only apply refuses (`422 ITEM_NOT_WRITABLE`): a read-only plan credential can plan a setting change, and a tenant admin still cannot apply a raised limit. The hook reads `key` from the stored row on update and delete, reads the frozen definition map, leaves an undefined key to stage 8, applies to `Actor::User` only, and uses the authority pinned at admission. A setting definition may declare `guard: true`: `config.apply.destructive-by-pat`, `config.managed-by-git`, every tenant-scope `identity.password.*`, `identity.session.*`, `identity.refresh.*` and `pat.*` setting, and `edge.cors.allowed-origin-patterns`. The two new settings allow tenant scope only. **PAT consent** covers every config type on the resource routes too: for `amr=pat` and `Actor::User`, every delete of a config item (a `DeleteGuard`, confirmed or not), a write of an `x-kn-grants` type, and a change against the stored row of an `x-kn-access` attribute need `config.apply.destructive-by-pat`, and a write of a guard setting is refused, each `403 DESTRUCTIVE_NEEDS_SESSION`. An apply step passes when the plan left it non-destructive or the apply holds consent (R32, R50). Cascades run past it only from a root it admitted. So a stolen PAT cannot change a grant or remove config around apply (→ Q2). This is a limit on config, not containment of a stolen PAT: records stay writable, and a PAT whose owner holds `MANAGE_USERS` can create a user on an admin profile or change a `users.profileId`, and so reach a signed-in session. Only scoped PATs would close that. The platform-admin settings routes (`/tenants/{id}/setting-values`, and the `put_platform` route at platform and tier scope) are `Actor::PlatformAdmin`, exempt from the hook, and each refuses a guard key itself when the caller's `amr` is `pat`, so break-glass needs a session | `core-settings/src/authz.rs`, `hooks.rs` |
| R50 | `POST /api/admin/config/approvals` records that a person approved one plan. The body is the plan request (tree, `environment`, `mode`, `planDigest`): the server recomputes the plan with the approver's own authority and refuses a different digest, so the approver is admitted on what they approve (→ Q3). A step the approver could not write is `422 ITEM_NOT_WRITABLE` here, and the recheck at consumption repeats it. It takes a signed-in session only, enforced by a route tag at the edge like `credential-issuance` and again in core. An approval is a row of `config_plan_approval`, not a collection, so no generic route reads or writes it, with a closed writer, RLS, and a unique live `(tenant, digest)`; expiry is `config.apply.approval-ttl-seconds` (3600). An apply on a PAT with that exact digest consumes it in the apply's transaction, after rechecking that the approver is active and still admitted; a rollback restores it, and it never serves twice. The `config-applies` row names the approver | Next. p2/37 R7 |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | One transaction per apply, replacing per-item try/catch and "re-run converges". | yes | A half-applied config with DDL is the failure this job must not have. Reference bugs 2, 3, 4, 20 |
| C2 | `full` mode deletes and resets. The reference import never deleted. | yes | Drift must be closable. Guiding rule 10: the plan shows deletes |
| C3 | `merge` replaces `overwrite`; `skip` is not kept. A `merge` tree updates what it names and leaves the rest. Keeping a tenant's own edits is provenance's job (bundles, 36). | yes | Two modes with one meaning each. Reference bug 6: preview and apply disagreed under skip |
| C4 | Plan digest and stale refusal, replacing an unbound `planId`. | yes | Approval is bound to what was reviewed |
| C5 | Destructive means the operation, never the row count. | yes | A count is out of date by apply time. Two transactions could otherwise disagree |
| C6 | No separate rollback. An undo is a `git revert` and a new plan. Dropped data stays gone, as in the reference. | yes | Reference rollback was schema only and had dead status code (bug 22) |
| C7 | Migration runs, steps, snapshots and versions tables are not built. `config-applies` and the metadata history replace them. | yes | One record of change. 0 requests in 30 days |
| C8 | `change_source` gains `APPLY`; `record_version` gains nullable `apply_id`. | yes | History is the apply record (README) |
| C9 | `x-kn-replace-on-change` joins the vocabulary, read only by the plan, and is set on `fields.fieldType`, `fields.referenceCollectionId` and the `field-types` storage attributes. `x-kn-filled` joins it too, set on hook-filled attributes (R12). `x-kn-immutable` is not added to them: it would move stage 5 ahead of alias normalization and refuse a stored type re-sent by alias. | yes (schema) | Rule 1: the plan reads data, not a type switch |
| C10 | `x-kn-grants` joins the vocabulary, set in the three grant collections' definitions, and `x-kn-access` marks a single attribute that changes access (R21). | yes (schema) | No type list in the engine |
| C11 | Self-lockout is flagged and needs `allowDestructive`. Every delete and reset is destructive too, so a bad merge cannot auto-apply a lost directory. | yes | A CI PAT that removes its own access has no way back but a human |
| C14 | `protected` and platform-exposure setting values leave the tree and the export: they are platform-managed, and p2/08's and p2/20's in-tree rule gains that case. Values of a `local` definition leave them the same way and are treated as `protected` values in R14, though a tenant user writes them (spec p3/15 C2). | yes | A value a tenant cannot write cannot be a tree's to delete |
| C12 | `ExportGuardMode` gains `Share`, used for the catalog guard. `AccessExclusive` on a tenant guard now also means "serialize every config writer". `narrow_for_apply` is a new narrowing that keeps DDL. | no | Holds schema-from sources still for the apply without blocking other tenants' applies or any export, unless a catalog writer is queued (A4) or the plan takes the administrator lock (R30). `narrow` sets `no_ddl`, which would poison the transaction at the first `TenantTx::ddl` |
| C13 | Errors are JSON:API with real statuses, replacing `200 {success:false}`. | yes | Rule 2. PC:115-160 |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `/api/migrations/**`, `migration_run`, `migration_step`, `metadata_snapshot` | Replaced by a plan and `config-applies` | inventory: 0 requests, 0 tenants, 0 rows |
| `POST /api/metadata/deployment-plan` | The plan is the deployment plan | 0 requests |
| Per-type apply commands (`layouts apply`, `menus apply`, …) | One file format, one apply | README Cut or merged |
| Promotions, sandbox diff, four-eyes | `later`; a pull request reviews, 37 | Decisions Q1 |
| `estimatedDuration` | Never measured | CVS:224-233 |

## 5. Decisions

No open questions.

**Q1. May a PAT apply a destructive plan?** **Decided (Craig, 2026-11-06), as recommended.** No, not by default. The plan gates do not stop a
stolen PAT: the same token can call `plans`, read the digest, then call `applies` with
`allowDestructive: true`, and drop every table atomically in two requests. PATs carry no scope;
they act as their owner. Admission stays as R11 states it, with no separate deploy permission, and
the tenant setting `config.apply.destructive-by-pat`, default false (R32), gates it. By default a
destructive apply needs a signed-in session, and a tenant that runs destructive changes from CI
turns the setting on in its tree, knowingly. Not chosen: a new `DEPLOY_CONFIG` permission, which a
stolen owner's PAT would hold anyway, or scoped PATs, a larger change to p2/01.

**Q2. Does the PAT limit reach the resource routes, and does it reach users?** **Decided (Craig, 2026-11-06), as recommended.** Config routes
yes, users no (R49). Outside `block` a stolen PAT could otherwise skip apply and delete one table at
a time, so Q1 would protect only one door. The cost: admin scripts on PATs that delete or edit
grants need the setting on. Users stay out because PATs provision users today: gating `users`
creates and `profileId`, `status` and `userType` changes would break that.

**Accepted limit (Craig, 2026-11-06).** A PAT whose owner holds `MANAGE_USERS` can still invite
itself a session, so Q1 raises the cost of that theft rather than stopping it (fifth review, H2).
Scoped PATs are the fix, as a follow-up to p2/01.

**Q3. May a person approve one destructive plan for CI?** **Decided (Craig, 2026-11-06), as recommended.** Yes (R50). Without it a tenant runs
each destructive change from a laptop or turns the tenant-wide setting on. Not chosen: removing
approvals and keeping those two paths.

## 6. Test map

Black-box cases are in `acceptance/config/`, tagged `forSlice('p2/31')`, and run against a real
stack. `unit` names are kn-core tests: `authz_it::config_plan::…` in `kn-core`'s integration module
(real PostgreSQL), the rest in the crate they name.

| Rule | Test | Where |
|---|---|---|
| R1, R3, R6 | `tests/plan.spec.ts › a tampered sealed tree is refused`, `› an unknown type is an error`, `› a path that disagrees with its key is refused` | black-box |
| R2 | `tests/plan.spec.ts › a mode that disagrees with the selection is refused`, `› an empty full tree is refused` | black-box |
| R1, R4, R5 | `tests/plan.spec.ts › a missing overlay entry names the item`; `core-config::tree::authored_sidecar_positions`, `core-config::tree::marker_at_unannotated_position_is_literal` | black-box, unit |
| R7, R9 | `tests/plan.spec.ts › a read-only type is not writable` | black-box |
| R8 | `tests/plan.spec.ts › an unresolved reference refuses the plan` | black-box |
| R10 | `tests/plan.spec.ts › a plan writes nothing` | black-box |
| R11, R48 | `tests/plan.spec.ts › a plan needs setup permissions`, `› anonymous is refused`; `authz_it::config_plan::hidden_row_refuses_whole_plan` | black-box, unit |
| R12, R13, R14, R15 | `tests/plan.spec.ts › an exported tree plans empty`, `› create, update and delete are listed by key`; `tests/apply.spec.ts › an omitted attribute is cleared`; `core-config::plan::defaults_do_not_plan_updates`, `core-config::plan::hook_filled_omission_keeps_stored`, `core-config::plan::reset_returns_package_content`, `core-config::plan::platform_exposure_rows_do_not_refuse_a_plan` | black-box, unit |
| R16, R20, C9 | `tests/plan.spec.ts › a changed field type is a destructive replace`; `core-config::plan::replace_keeps_tree_held_grants`, `core-config::plan::merge_replace_refuses_unnamed_cascade_member`, `core-config::plan::alias_of_a_stored_type_is_not_a_replace`, `core-config::plan::replace_of_public_reference_is_refused`, `core-config::plan::deferred_drop_pulls_its_parent_table`, `core-config::plan::removal_order_child_sorts_before_parent`, `core-config::plan::mutual_references_promote_a_field`, `core-config::plan::root_after_a_late_root_is_late`, `core-config::plan::package_cascade_member_refuses_replace`, `core-config::plan::deferred_edge_is_never_replace_on_change` | black-box, unit |
| R17, R20 | `tests/plan.spec.ts › steps follow dependency order`; `tests/apply.spec.ts › a display field applies through the deferred pass`, `› a collection with a display field can be deleted`; `core-config::plan::order_and_deferred`, `core-config::plan::early_delete_frees_quota_and_column` | black-box, unit |
| R18, R32, C5 | `tests/plan.spec.ts › a dropped column is destructive even with no records`, `› the count of affected records is shown and changes no flag`, `› a delete with no DDL is destructive`; `tests/apply.spec.ts › a destructive plan needs allowDestructive` | black-box |
| R19 | `tests/plan.spec.ts › a delete in use is refused at plan time`; `tests/apply.spec.ts › a display field can be repointed and the old field deleted` | black-box |
| R21, R22, C10, C11 | `tests/plan.spec.ts › a grant change is in the access section`, `› a grant addition needs consent`, `› removing the caller's own setup access is flagged`; `authz_it::config_plan::last_admin_refused_in_a_mixed_apply` | black-box, unit |
| R23, R33 | `core-config::plan::bundle_reset_is_blocked`, `core-config::plan::adopted_reset_is_blocked`, `authz_it::config_plan::reset_after_package_upgrade_converges` | unit |
| R24, R25, R26 | `tests/plan.spec.ts › the digest is stable across calls`, `› a plan is not stored`, `› the plan binds its tree, its base and its mode`; `core-config::plan::digest_differs_across_tenants_and_ddl` | black-box, unit |
| R27, R28 | `tests/apply.spec.ts › drift is a non-empty full plan`, `› a validator refusal at apply leaves nothing` | black-box |
| R29, R31, R32, C4 | `tests/apply.spec.ts › a stale plan is refused`, `› apply needs a plan digest`, `› a PAT needs the setting for a destructive apply` | black-box |
| R30, R41, C12 | `authz_it::config_plan::lock_order_matches_universal_order`, `authz_it::config_plan::two_applies_serialize`, `authz_it::config_plan::pool_one_no_second_checkout`, `authz_it::config_plan::pgbouncer_transaction_mode`, `authz_it::config_plan::public_ddl_runs_last_and_times_out`, `authz_it::config_plan::admin_lock_only_when_flagged`, `authz_it::config_plan::false_admin_flag_is_stale`, `authz_it::config_plan::lock_budget_is_apart_from_deadline`, `authz_it::config_plan::demoted_during_the_wait_is_refused`, `authz_it::config_plan::ddl_session_stays_bounded`, `authz_it::config_plan::two_tenants_public_ddl_no_deadlock`; races A1–A7 below | unit (real PG) |
| R33, R35 | `tests/apply.spec.ts › apply runs the write pipeline`; `authz_it::config_plan::no_store_call_outside_pipeline` | black-box, unit |
| R34, R39, R40, C8 | `tests/apply.spec.ts › an apply is recorded`, `› history names the apply`, `› a refused apply is recorded`; `authz_it::config_plan::cascade_history_names_the_apply` | black-box, unit |
| R36, C1 | `tests/apply.spec.ts › a failure rolls back the DDL too`; `authz_it::config_plan::crash_before_commit_leaves_nothing` | black-box, unit |
| R37 | `authz_it::config_plan::a_rewriting_hook_is_not_converged`, `authz_it::config_plan::a_lost_cascade_child_is_not_converged`, `core-config::plan::keep_modified_is_not_compared`, `authz_it::config_plan::unedited_package_keep_converges`, `authz_it::config_plan::consented_self_lockout_commits`, `authz_it::config_plan::steps_after_a_removed_permission_still_run` | unit |
| R38 | `tests/apply.spec.ts › applying twice changes nothing` | black-box |
| R42, R43 | `authz_it::config_plan::create_over_keep_deleted` | unit |
| R44, R45 | `tests/apply.spec.ts › an oversized tree is refused whole`; route-table snapshot; `core-config::tree::checked_while_reading` | black-box, unit |
| R46, R47 | `tests/cli.spec.ts` | black-box |
| R17, R30 (a whole tree in one apply) | `authz_it::config_order`, `core_metadata::graph::tests::a_type_comes_after_the_types_it_names` |
| R14, R49, C14 | `tests/plan.spec.ts › a protected setting is not writable by a tree`, `› a protected value never reads as a delete`; `tests/apply.spec.ts › a PAT cannot write a guard setting`, `› a PAT cannot delete by the resource route`; `authz_it::config_plan::a_delete_after_a_removed_grant_keeps_pinned_authority`, `authz_it::config_plan::unwritable_is_outside_the_digest`, `core-authz::hooks::non_destructive_apply_step_passes_pat_consent`, `core-authz::hooks::create_at_default_is_no_access_change` | black-box, unit |
| R50 | `tests/apply.spec.ts › an approval lets a PAT apply that digest once`; `authz_it::config_plan::approval::expired_refused`, `authz_it::config_plan::approval::other_tenant_refused`, `authz_it::config_plan::approval::rollback_restores`, `authz_it::config_plan::approval::replay_refused`, `authz_it::config_plan::approval::demoted_approver_refused`, `authz_it::config_plan::approval::approver_must_be_able_to_write`, `authz_it::config_plan::approval::no_generic_route` | black-box, unit |
| Round trip (Definition of done) | `tests/round-trip.spec.ts › export, apply to an empty tenant, export again is byte-identical` | black-box |

**Required races (real PostgreSQL, unit level):**

| ID | Trigger | Required result |
|---|---|---|
| A1 | UI write commits between plan and apply | `PLAN_STALE`, nothing written |
| A2 | UI write waits behind an apply's tenant guard | It runs after commit, on the new state; no deadlock with metadata or DDL locks |
| A3 | An export or plan starts during an apply | It waits, then sees all or nothing of the apply |
| A4 | Platform setting definition change during an apply | It waits on the catalog guard. While it waits, later `SHARE` requests queue behind it, so every tenant's exports and applies stall until `config.apply.lock-timeout-ms`, then `503`. Without a queued writer, other tenants' applies run unless they need the administrator lock |
| A5 | Crash after the last step, before commit | No row, no DDL, no event; re-plan equals the first plan |
| A6 | Connection lost at commit | Client sees an error; re-plan is empty if it committed and unchanged if not |
| A7 | A large apply | **No speed is promised for 10,000 steps, and none is tested (Craig, 2026-12-24):** an apply past `config.apply.deadline-seconds` answers `503` and changes nothing. Handlers reload a tenant once per burst; plain record traffic on untouched tables is unaffected. Callers of the shared metadata fence on that tenant (`identity-security-admission`, `identity-security-subject`, `platform-caller-admission`) wait for the apply, bounded by their own lock budget, not the apply's deadline |

The races are in `authz_it::config_plan`: A1 `a_write_after_the_plan_makes_it_stale`, A2
`a_ui_write_waits_for_an_apply`, A3 `an_export_and_a_plan_wait_for_an_apply`, A4
`a_definition_change_waits_for_an_apply`, A5 `crash_before_commit_leaves_nothing`, A6
`a_lost_connection_is_an_error_and_changes_nothing`. A7 has no test (Craig, 2026-12-24).

## 7. Contracts touched

kn-protocol first: `openapi/core/config-plans.yaml`; `schemas/config/config-plan.v1.schema.json`
(requests, plan document, `config-applies` resource); errors `TREE_INVALID`, `TREE_EMPTY`,
`OVERLAY_MISMATCH`, `ENV_VALUE_IN_BASE`, `ITEM_NOT_WRITABLE`, `REFERENCE_UNRESOLVED`,
`REFERENCE_CYCLE`, `PLAN_STALE`, `PLAN_BLOCKED`, `DESTRUCTIVE_NOT_ALLOWED`,
`DESTRUCTIVE_NEEDS_SESSION`, `REPLACE_PUBLIC_REFERENCE`, `APPLY_LIMIT_EXCEEDED`, `APPLY_NOT_CONVERGED`; `x-kn-grants`,
`x-kn-replace-on-change`, `x-kn-filled` and `x-kn-access`, with the `fields` and `field-types` schemas regenerated; digest vectors for
the plan and base domains; `config.apply.*` setting definitions, `config.apply.destructive-by-pat` among them; `guard` on setting definitions; `config-approvals`; `core.config.plans` and
`core.config.applies` routes with their policies.

kn-sdk-rust: `ExportGuardMode::Share`, `narrow_for_apply` (keeps DDL; a closed purpose like `TenantTx::ddl`, under rule 4, no new role; plain `narrow` keeps `no_ddl`, and the doc at `security.rs` changes), a lock budget argument on `begin_program` and export `begin`, which today set `lock_timeout` to the remaining deadline, `DdlSession` statements inside `bounded()` with the remaining budget restored instead of `DEFAULT`, and one platform advisory lock for DDL on `public` targets. kn-core's effects queue that DDL through the apply context, as the plan decided it (R30); kn-db cannot know a target. kn-core migration: `config-applies`, `config_plan_approval`, `guard` on setting definitions, the `change_source`
check, `record_version.apply_id`. No new event type.

**Prerequisites:** slice 20's strict builder, codec and snapshot admission; every config writer
in p2/20's writer table taking the tenant guard (R31 depends on it, and one writer that skips it
breaks R31 silently); core's body limit per route; `config::load`'s item-form reader running on the writing transaction (R37); a mixed `UserWritePlan` that allows `collections` and `fields` writes beside user and grant writes, so `check_security_commit` runs at all (R22); `Pipeline::with_apply` (R34); hooks G2 and G3 and `KeyCache` reading the apply's shared map and graph (R33); `Item.ownership` (R23); `protected` and platform-exposure setting values out of `in_tree` and p2/20's export (R14), with `protected`, exposure and `guard` added to the annex's fact list and `DefinitionRows`; `amr` and the pinned permissions on `UserAuthorization` (R49), which holds neither today; `CedarPermission` deciding on the pinned principal under `with_apply` (R37); the PAT consent hook and `DeleteGuard` on every config type (R49); `amr` reaching the platform settings routes (R49); `provenance::record_reset` (R33); `ConfigChanged` handlers that coalesce a burst per tenant (R35); `may_write` as a `setting-values` access hook (R49); `ValueValidator`, `DefinitionRows` and `PlatformRows` reading the frozen map, not the live settings registry, under apply (R30); `Graph::deferred` excluding replace-on-change attributes (R16); the administrator footprint exported as one predicate from `store.rs` (R30).

**Hazards for the implementer:**

- `Tx::security_fence` takes the metadata lock lazily, per collection. Under apply the coordinator
  already holds it, and no write may reach a lock outside the declared order.
- `CedarPermission` answers `converging` when a collection's `authorization_version` differs from
  the evidence's. Apply's evidence is pinned at admission; a write after the apply's own
  revision bump must not read as converging.
- `UserAuthorization::permits_security_write` must see the plan's whole footprint.
- Hooks read tenant catalogs inside the transaction (`tenant_catalog`), which is why `_define` works
  in one transaction. A hook that reads a registry instead would not see an item created earlier
  in the apply. Round trip on a fresh tenant finds these.
- `ALTER TABLE` takes `ACCESS EXCLUSIVE` on that table until commit. A long apply holds record
  traffic on tables it alters; `config.apply.deadline-seconds` bounds it, and the plan lists the
  tables.
- A reference to a tenant-scoped system collection is `REFERENCES "public"."platform_user"`
  (`core-storage/src/plan.rs`, `kn-db/src/ddl.rs`). Adding that key takes `SHARE ROW EXCLUSIVE` on
  the shared table, and dropping it or its child takes `ACCESS EXCLUSIVE`, for every tenant, until
  commit, and any system collection's table is such a target. That is why R30 runs such DDL last; p2/12 removed this class of lock for `public.tenant`.

## 8. Docs to update

kn-core `docs/config-types.md`, `docs/schema.md`, `docs/errors.md`, `CLAUDE.md` package map;
kn-dev `CLAUDE.md` (`kn config`); `acceptance/config/README.md`;
`core.storage.schema-migrations` notes when built; this status line. The README's Definition of
done places the round trip in `metadata-contract/`; it is in `acceptance/config/` because it
needs a second tenant, and it still walks every type the stack serves.

## 9. Independent review

An adversarial subagent with no sight of the extractor's reasoning reviewed this spec on 2026-11-06
against the sources above, without running PostgreSQL. **Verdict: blockers remain**, with 2 P0, 9 P1
and 6 P2 findings. The extractor spot-checked the code claims, then changed the text. A further
independent pass followed, below, and security slices also get the reviewer bot.

| # | Severity | Finding | Closed by |
|---|---|---|---|
| 1 | P0 | A field `replace` silently dropped its grants, so a `HIDDEN` field became visible | R16, R20, R21, R37 |
| 2 | P0 | Item deletes and resets were not destructive, so a merge could auto-apply them | R18, R21, C11. Not taken: a delete budget for `full`. Every delete now needs consent bound to exact steps, and p2/37 stops such a plan in CI |
| 3 | P1 | The gates add nothing against a stolen PAT | R32 and Q1, a product call |
| 4 | P1 | The stated transaction could not run DDL, and R37 had no builder | R30, R37, C12, §7 |
| 5 | P1 | DDL held shared `public` table locks across tenants until commit | R17, R18, R30, hazards |
| 6 | P1 | Deletes of a collection with a display field failed; repointing was wrongly refused; creates before deletes broke swaps | R17, R19 |
| 7 | P1 | `reset` did not converge and could overwrite an adopted row | R23, R33 |
| 8 | P1 | The digest missed the tenant, DDL, cascades, flags and schema closure, and p2/37 bound no review | R24; p2/37 R7 |
| 9 | P1 | "As stage 6 stores it" is false on update | R12, R15, C9 |
| 10 | P1 | Lockout missed real cases, and the last-admin check may not run | R22, §7 |
| 11 | P1 | The stated permissions were too narrow | R11; p2/37 R10 |
| 12 | P2 | The step bound was unreachable at O(n²) | R33, R45, A7 |
| 13 | P2 | Cascade writes were unattributed | R34 |
| 14 | P2 | `x-kn-immutable` would change stage order | R16, C9 |
| 15 | P2 | Pre-lock work contradicted the locked program | R10, R30, R45 |
| 16 | P2 | Tree-form holes: markers, dropped manifests, other overlays | R1 |
| 17 | P2 | Internal contradictions (R38 and R39, coalescing, R28, R11 and platform exposure, R14 and G3) | R14, R28, R35, R38, R39, A7 |

### Second review

A fresh subagent audited those closures on 2026-11-06, by constructing each failing scenario against
the code, without running PostgreSQL. **Verdict: blockers remain.** Of findings 1 to 11, three were
closed (2, 6, 9), seven partly closed and one (3) open, and it found 18 new defects: 1 P0, 7 P1, 10
P2. The extractor confirmed N1 and N2 in code and changed the text as below. **This text has not
had a third independent review.**

| # | Severity | Finding | Closed by |
|---|---|---|---|
| 1 | partly | A package `HIDDEN` grant was a consented loss in `full` | R16 now refuses it |
| 3 | open | A stolen PAT could lift the guard, then delete | N4 |
| 4, 10 | partly | R37's disclosure blocked a consented `selfLockout` | N9 |
| 5 | partly | Deferral broke `replace`; the administrator lock is larger | N2, N3 |
| 7 | partly | `content_hash` source; more non-pipeline writes | R33 |
| 8 | partly | The reviewed-digest comparison was fragile | N6 |
| 11 | partly | Per-key setting permission missing | N1 |
| N1 | P0 | Apply bypassed settings write check 4, so a tenant admin could raise quotas from a tree | R33, R49 |
| N2 | P1 | The administrator lock is one platform-wide key | R29, R30, C12, A4 |
| N3 | P1 | `replace` of a reference to a system collection could not work | R16 refuses it |
| N4 | P1 | Guard settings were writable by what they guard | R18, R32, R49; p2/37 R16 |
| N5 | P1 | A PR plan had no safe credential, and its digest was forgeable | p2/37 R6, R10 |
| N6 | P1 | The reviewed-digest comparison stopped on normal events, and dispatch bound nothing | p2/37 R7 |
| N7 | P1 | The default git flow could not delete | R50; p2/37 R7 |
| N8 | P1 | Bundle rules contradicted R13, R14, R33 | R13, R14, R33; p2/36 R20 |
| N9 | P2 | R37 disclosure against `selfLockout` | R37 |
| N10 | P2 | No lock budget apart from the deadline | R41, §7 |
| N11 | P2 | `DdlSession` outside the deadline | §7 |
| N12 | P2 | Lock-queue claims too strong | R30, A4, hazards |
| N13 | P2 | Stage 8 reads the live settings registry | §7 |
| N14 | P2 | Access widening needed no consent | R18 |
| N15 | P2 | Deferred edges on immutable attributes | R16, §7 |
| N16 | P2 | An unbuildable notification rule | p2/37 R8 |
| N17 | P2 | Rename and replace provenance undefined | R16 |
| N18 | P2 | A7 overclaimed | A7 |

R50 goes beyond the decided Q1, and Q3 decided it.

### Third review

A fresh subagent audited the second round on 2026-11-06, without running PostgreSQL; GitHub
`workflow_run` behaviour came from its knowledge, not a test. **Verdict: blockers remain**: four P1
and no P0. It marked the second round's closures of 1, 4, 5, 7, 10, 11, N2, N3, N6 and N7 closed,
and 3, 8, N1, N4, N5 and N8 partly, all covered below.

| # | Severity | Finding | Closed by |
|---|---|---|---|
| F1 | P1 | Protected settings made plans permanently refused | R14, C14, §7 |
| F2 | P1 | R37 refused legitimate plans | R37 |
| F3 | P1 | "Access cannot widen" was false: owner scope, security settings | R18, R21, R49 |
| F4 | P1 | The guard stopped only the apply path | R49, Q2 |
| F5 | P2 | `amr` fail-closed contradicted break-glass | R32, R49; p2/37 R17 |
| F6 | P2 | `workflow_run` forks, check mechanism, Environments, plan PAT | R11, R24; p2/37 R6, R10, R11 |
| F7 | P2 | Column reuse past `REPLACE_PUBLIC_REFERENCE` | R16 |
| F8 | P2 | Bundle outside the digest; seeds resume; `adopt`; round trip | R24; p2/36 R9, R16, R27 |
| F9 | P2 | Hook details unstated | R49, §7 |
| F10 | P2 | Admin deadline and a false flag | R30 |
| F11 | P2 | Approvals undefined and forgeable | R33, R50, §6, §7, Q3 |
| F12 | P2 | Every new grant stopped CD | R18 |
| F13 | P2 | Small text items | R24, R39; p2/37 R7, R19 |

### Fourth review

A fresh subagent audited the third round on 2026-11-06, without running PostgreSQL or GitHub.
**Verdict: blockers remain**: four P1, twelve P2, no P0. It marked F2, 8, N1, N4 (tenant path) and
N8 closed, and F1, F3, F4, 3 and N5 partly, all covered below.

| # | Severity | Finding | Closed by |
|---|---|---|---|
| G1 | P1 | A read-only credential could not plan a setting step | R24, R49 |
| G2 | P1 | The PAT hook refused what R18 calls non-destructive | R18, R21, R49 |
| G3 | P1 | Pinned authority covered settings only, so steps after a lockout failed | R37, §7 |
| G4 | P1 | Platform-exposure values still refused exports | R14, C14; p2/08; p2/20 R1 |
| G5 | P2 | The delete gate was unbuildable and overclaimed | R49 |
| G6 | P2 | Guard list and `x-kn-access` were incomplete | R21, R49, C10 |
| G7 | P2 | Plan admission against p2/20; PAT permissions | R10, R11; p2/37 R10 |
| G8 | P2 | The apply credential's `selfLockout` was shown to nobody | R24 |
| G9 | P2 | `approve` had no way to get a session | R46 |
| G10 | P2 | Platform and tier routes; the break-glass path | R49; p2/37 R17 |
| G11 | P2 | C14 was absent from p2/08 and p2/20 | p2/08; p2/20 R1; §7 |
| G12 | P2 | Bundle `decide` had no tree-side hash | p2/36 R6 |
| G13 | P2 | The lock budget was read after the locks | R45 |
| G14 | P2 | A session admin can leave `block` by apply | p2/37 R16 |
| G15 | P2 | `Repos` omitted kn-identity and kn-edge | Status block |
| G16 | P2 | The hook ran check 4 only | R49 |

### Fifth review

A fresh subagent audited the fourth round on 2026-11-06, without running PostgreSQL or GitHub; it
traced invitation emission but not claim redemption. **Verdict: blockers remain**: two P1, six P2,
no P0. It marked G1 to G4, F1, F3, F4 for settings and N5 closed, and finding 3 partly. **No reviewer
has read the closures below, so no review has yet reported "no blockers".**

| # | Severity | Finding | Closed by |
|---|---|---|---|
| H1 | P1 | A deferred `DropTable` broke the early `DropTable` of its parent | R16, R17 |
| H2 | P1 | "A stolen PAT cannot change access" was false through `users` | R49 and §5 state the limit, accepted by Craig, 2026-11-06 |
| H3 | P2 | The pin was not placed under the locks | R30 |
| H4 | P2 | Seeds must not reuse the apply's clone | p2/36 R15 |
| H5 | P2 | An approver could lack authority for a step | R50 |
| H6 | P2 | R21 against R18; R2 against bundle mode | R2, R21 |
| H7 | P2 | Protected values do not travel | R14 |
| H8 | P2 | The required plan status can be forged | p2/37 R6 |

### Confirmation pass

A fresh subagent checked the fifth round's closures on 2026-11-06, reading code without running it.
**Verdict: blockers remain**: H1 partly closed, H3 to H8 closed. It found no regression beyond these
and no out-of-scope P0 or P1.

| # | Severity | Finding | Closed by |
|---|---|---|---|
| J1 | P1 | Reverse `Graph::order` does not order table drops; mutual references had no order | R17, R16 |
| J2 | P2 | p2/37 R16 still claimed the stronger PAT guarantee | p2/37 R16 |
| J3 | P2 | Step 7 membership was unspecified for `DropTable` | R30, §7 |
| J4 | P2 | Step 7 against `check_security_commit` was unstated | R30 |

A further fresh subagent then checked J1 to J4 on 2026-11-06, walking `orders` and `order_lines`, a
three-table chain, mutual references and a self-reference through R17, reading code without running
it. **Verdict: no blockers.** PostgreSQL behaviour stays unverified. Its three P2 notes (a root after
a late root, a promoted field its own collection names, `replace` deletes as roots) were then closed
in R17; that wording alone was not re-read by a reviewer.

## 10. As built

- **Approvals at the edge.** `core.config.approvals` reuses the route tag `credential-issuance`:
  the edge refuses a PAT on it, and core refuses again on `amr`, so a stolen PAT cannot approve.
- **One apply builds a whole tree.** A save that looks up another type by a name no reference
  declares (a connected app's `signupProfile` and `permissions`, a process's lifecycle, a template's
  fields) failed when the two sorted the wrong way. R17's `applyAfter` orders those types, and
  `flow.run`'s `parameters.flow` is a declared reference (p3/03 C17). A derivation's lookup orders
  its field after the field it reads in the other collection (`config::lookup_edges`, p8/16). DB tests:
  `authz_it::config_order`.
- **Known gaps in one apply.** An `approval-processes` item that names an approver by email plans
  `REFERENCE_UNRESOLVED`: `users` is data, so no user is an item. One with `fieldUpdates` on a
  collection the same apply creates answers `400 fieldUpdateNotPermitted`: the writer's access is read
  from the compiled bundle, which does not hold the collection until the apply commits. Apply the
  process in a second apply.
- **Route ceilings.** The plan, apply and approval write routes set `maxBodyBytes` 268435456 and
  `readMs` 3660000 as outer bounds at the edge. The settings stay the limit an operator tunes:
  `config.apply.max-request-bytes` is checked while the tree is read (R45).
- **`touchesAdministrators` in a merge.** R30's check that a true flag names a footprint type
  reads the tree's paths, and only for `merge`: a `full` tree can remove footprint items it does
  not name, so R31 decides those. A merge whose flag is true without such a path does not take the
  platform-wide lock.
- **Lock wait.** A lock wait that ends at the admin lock answers `503 SCHEMA_BUSY` like the
  others, not `DATABASE_BUSY`.
- **Approver authority.** Consumption rechecks the approver (R50): active, not portal,
  `VIEW_SETUP` and `CUSTOMIZE_APPLICATION`, the same visibility check, and a non-empty `unwritable`
  list refuses `422`. The recheck reads platform-admin grants in the preparing transaction.
- **CLI.** `kn config approve` takes `--issuer` and `--client-id` (default `kelta-cli`) for the
  browser sign-in. `kn config apply` accepts `--environment`, which must match the plan. A
  directory walk skips `.git`.
- **Personal rows.** R49's consent hooks skip a write on `Pipeline::for_owner`: a personal row
  (p2/22 P3) is one user's data, outside every config surface, so a PAT keeps its own favorites.
- **A3 after commit.** p2/24's D3 check reads the authorization bundle, which an apply invalidates.
  An export that waited for the apply also waits for the bundle (`settled_definition_view`, until
  the export's deadline) instead of answering `503` in the moment after the commit.
- **Deadline.** Past `config.apply.deadline-seconds` (or the admin deadline) the transaction
  refuses every statement, so the apply answers `503 DATABASE_BUSY` with `Retry-After`, whatever
  step was running, never the step's own error.
- **A7 was dropped** (Craig, 2026-12-24): a 10,000-step apply is not a job to test. In a debug build
  1,000 menu steps take about 11 s and 10,000 about 96 s on a developer machine; on the CI runner
  10,000 pass the 120 s deadline and answer `503`. Two validators read more than they need on each
  write, should large applies matter: `ui-menus` lists every route, `global-picklists` every
  picklist and field (p2/15's), which makes many picklists quadratic.
- **Migration.** `0041_config_apply.sql`.
- **Edge cache header.** Core answers a plan with `Cache-Control: private, no-store` (R25); the
  edge's seeded `api` header profile replaces it with `no-store`, which is what a client sees. The
  black-box case checks `no-store`.
- **Black-box run (2026-11-07).** `tests/plan.spec.ts`, `apply.spec.ts` and `cli.spec.ts` passed on
  a local all-in-one test stack with the Phase 2 overlay (kn pinned to kn-core v0.31.0, kn-identity
  v0.6.3): 44 passed, 9 skipped. The skips need `PAT_TOKEN` or `MEMBER_TOKEN`, edited grants or
  an environment value, which the gate fixtures supply. R46 and R47 (`cli.spec.ts`) all passed.
