# P4.03 — Install, consent, upgrade, uninstall

> **Status:** 🟡 Spec reviewed (Craig, 2026-11-11: "Auto-approve everything"; drafted
> 2026-11-11). Security slice: the spec gets the reviewer bot, and its answers are in §9. Code PRs
> touch security paths: kn-core `crates/core-modules/` (the install plan, the consent bound, the
> install apply, the lifecycle notices, the calls to spec p4/02's principal functions),
> `crates/core-api/src/modules/` (the `tenant-modules`, `tenant-module-plans` and
> `tenant-module-applies` routes), `crates/core-wasm/` (binding rows written and deleted by the
> apply), `crates/core-authz/` (`serviceGrantable: false` on `MANAGE_MODULES`, the caller's grants
> read for the bound) and `crates/core-metadata/src/actor.rs` (a module package written as
> `PlatformWriter::MODULE_HOST`). The apply route's `session-only` tag is a route row of kn-core's
> package; kn-edge's `pat-no-session-only` policy enforces it unchanged. They merge on green under
> rule 10's Phase 4 exception, and each PR body names the security paths it touches.
> **Repos:** kn-core, kn-protocol, kn-dev (`acceptance/modules/`) · **Extractor session:** the
> p4/03 extractor session, 2026-11-11 · **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `f0d4278`. Trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths are relative to the `kelta-io/kelta` checkout. `W/` =
`kelta-worker/src/main/java/io/kelta/worker/`, `MIG/` =
`kelta-worker/src/main/resources/db/migration/`, `UI/` = `kelta-ui/app/src/`, `DOC/` =
`.claude/docs/`. Short names: `ES` = `W/module/ExternalModuleService.java`, `PL` =
`W/module/ExternalModulePlanner.java`, `MC` = `W/controller/ModuleController.java`, `MP` =
`W/module/ModuleMetadataProvisioner.java`, `UN` = `W/module/ModuleUninstaller.java`, `SP` =
`W/service/ModuleServicePrincipalService.java`, `REG` = `W/module/ExternalModuleRegistry.java`,
`HC` = `W/module/ModuleHttpClient.java`, `PS` = `W/module/ModuleProvenanceStore.java`. "Spec
p1/NN", "p2/NN", "p3/NN" and "p4/NN" are other slices, and their terms are used as defined there:
`TenantTx`, `PlatformTx`, `ConfigChanged`, the plan and apply of spec p2/31 (plan digest, tenant
guard, `PLAN_STALE`, access section, destructive step), provenance decisions of spec p2/36
(`provenance::decide`, `provenance::removal`), module versions and their two stores (spec p4/01),
service principals, the module call client and `PlatformWriter::MODULE_HOST` (spec p4/02), wasm
bindings and the install checks (spec p4/11). The README's design calls 1, 2, 4 and 5 and its
Decisions Q1 and Q2 apply.

## 1. Scope

Inventory rows: `core.modules.install-plan`, `core.modules.registry` (the tenant half).

Today a tenant admin installs a module from its manifest URL. A plan shows what the module's
package adds, what its service principal may do and what the module calls. The admin consents,
and the platform provisions the package, creates the principal, registers the capabilities and
tells the module. Disable stops the module's work, enable resumes it, upgrade applies a newer
version and keeps the tenant's edits, and uninstall removes what the module added and keeps the
tenant's data. Kelta Next keeps those jobs. It changes what is unsafe or lossy today: the install
is one transaction, consent is recorded and bound to what the consenting admin holds, the plan is
the exact work the apply does, the module is told after commit and retried, and disable ends the
principal's tokens.

This slice builds:

- **`tenant-modules`**, a JSON:API resource: one row per installed module of a tenant, its
  version, its state (`pending`, `active`, `failed`, `disabled`), its consented grants and its
  principal. `PATCH {enabled}` enables and disables.
- **The module plan** (`POST /api/tenant-module-plans`): for an install, an upgrade or an
  uninstall, everything the apply would do. It covers the package's steps against the tenant,
  every grant, capability, egress host, credential read and required port the admin consents to,
  the blockers and the warnings. It is computed, never stored, and identified by its digest.
- **The module apply** (`POST /api/tenant-module-applies`): the admin's consent to one plan
  digest, applied in one transaction through spec p2/31's engine. The package's rows get
  provenance `module:<id>@<version>`. The apply also creates or updates the principal and writes
  the wasm bindings. Its row is the consent record.
- **Lifecycle notices**: `installed`, `upgraded`, `enabled`, `disabled` and `uninstalled` calls to
  the module, sent after commit through spec p4/02's call client, in order, retried on the job
  queue.
- **The uninstall plan**: what is removed, what stays and why, and the module's data, kept unless
  the admin removes it.

It moves no gate suite. Its black-box cases are `acceptance/modules/tests/install-consent.spec.ts`
(`forSlice('p4/03')`), which the Phase 4 gate runs (slice 15). Spec p4/02's 9 cases that need an
installed module and spec p4/11's install cases run once this slice is built: this slice fills
their install helpers (`acceptance/modules/support/installs.ts`, `support/wasm.ts`).

### Terms

| Term | Meaning |
|---|---|
| install | One `tenant-modules` row: one tenant's install of one module, at one version. A tenant has at most one install per module id. |
| version | A stored module version (spec p4/01 C15): a `tenant_module_version` row of the tenant (`source: tenant`) or a `module_version` row of the platform registry (`source: platform`). |
| package | The version's package document (spec p4/01 C8): `package.json` plus tree files. |
| package key | `module:<id>`. The `package_key` of the install's `package_install` and `package_resource` rows (spec p1/03). Their `package_version` is the installed version, so a row's provenance reads `module:<id>@<version>`. |
| plan | The answer of `POST /api/tenant-module-plans` for one operation (`install`, `upgrade`, `uninstall`). It writes nothing. |
| consent | An admin's apply of one plan digest. It approves every grant, capability, egress host, credential read and package step the plan listed, all or nothing. |
| grants | The version's declared `permissions` (spec p4/02 C15a): `system`, `objects`, `fields`. `API_ACCESS` is always added. |
| widening | An upgrade's change that gives the module more than the installed version had (C25). |
| notice | A lifecycle call to the module's `POST {baseUrl}/lifecycle` (C22). |
| acknowledged | The module answered `2xx` to the `installed` or `upgraded` notice of the installed version. |
| contributor | Core code that turns one manifest list into tenant state at apply (C10). Spec p4/11's wasm bindings are the first. |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | Before installing, the admin sees a plan: the metadata the package adds or changes, the permissions the module's principal gets, the capabilities it registers (actions, schedules, event subscriptions, hooks), the hosts it calls and the credentials it reads. A plan writes nothing. | `PL:121-206`, `:320-424`; `MP:53-61` |
| R2 | A plan can have blockers. A plan with blockers is shown but cannot be applied. | `PL:52-66`, `:202-204`; `MC:166-186`, `:325-339` |
| R3 | The install applies only the plan the admin saw: the request carries the plan's hash, and a plan that changed since is refused. | `PL:44-47`, `:536-552`; `ES:122-125`, `:351-359`; `MC:354-359` |
| R4 | A tenant has at most one install of a module. | `MIG/V1__baseline.sql:4935` (`uq_tenant_module`) |
| R5 | The install provisions the package's collections, fields and other metadata. It records which rows the module created and which tenant rows it adopted. An existing tenant row with the same name is adopted, not overwritten. | `MP:53-61`, `:125`; `PS:44-66`; prod: 10 adopted collections in 2 tenants |
| R6 | The install creates the module's service principal with the module's declared grants. | `ES:252-264`; `SP:258-285` |
| R7 | The module is told when it is installed, upgraded, enabled, disabled and uninstalled. A module that refuses the `installed` or `upgraded` notice leaves the install failed. | `HC:47`, `:127-149`, `:255-267`; `ES:281-287`, `:342-349` |
| R8 | A disabled module does no work: its hooks are unregistered, its actions fail, its schedules are skipped and its credential reads are refused. | `ES:192-200`; `REG:50-56`, `:382-389`; `W/service/ScheduledJobExecutorService.java:190-211`; `DOC/specs/module-platform/9-external-modules.md:296-298` |
| R9 | Enable resumes a disabled install. Enabling a failed install retries it. | `ES:177-188`; `MC:233-254` |
| R10 | An upgrade applies the new version's package and grants. A row the tenant edited keeps the tenant's edit. | `ES:147-160`, `:258-261`; `SP:308-347`; `MP:125`, `:169`, `:182` |
| R11 | An upgrade plan shows when the new version widens the module's grants. | `PL:447-451`; `UI/components/modules/ModulePlanReview.tsx:138-145` |
| R12 | An upgrade to a lower version is refused. | `PL:289-292` |
| R13 | The uninstall plan lists what is removed and what is kept, and why. A collection that holds data is kept unless the admin asks to remove the data. | `UN:30-43`, `:125-185`, `:197-201`; `UN:113` (`purgeData`) |
| R14 | The uninstall removes only what its plan listed, under the plan's hash. | `UN:90-115`, `:206-253`; `MC:301-316` |
| R15 | Uninstall deactivates the principal for good. | `SP:349-373`; spec p4/02 R10 |
| R16 | Every install, upgrade, enable, disable and uninstall tells the other replicas (a config event). | `W/module/ModuleConfigEventPublisher.java:24-49` |
| R17 | A tenant admin installs a version the platform operator registered or any module by URL (Q1). | `ES:121-144`; prod: 3 installs by URL in 30 days |
| R18 | Installing, upgrading, enabling, disabling and uninstalling need a setup permission, fail closed. Today it is `CUSTOMIZE_APPLICATION`; Kelta Next uses spec p4/01's `MANAGE_MODULES` with it (C4). | `MC:45`, `:60`, `:102-115` |

## 3. Deliberate changes

### The resources

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **`tenant-modules`** (JSON:API, spec p2/40; shape: Annex A). Table `tenant_module` (tenant-scoped, RLS forced, every access in a `TenantTx`): `id uuid` (UUIDv7), `tenant_id`, `module_id`, `tenant_module_version_id` and `module_version_id` (exactly one set, `CHECK`; each a foreign key `ON DELETE RESTRICT`), `version`, `enabled`, `principal_id` (unique, a foreign key to `platform_user`, spec p4/02 C16), `acknowledged_version`, `last_error jsonb`, `notice_sequence`, `delivered_sequence`, `installed_at`, `installed_by`, `upgraded_at`, `updated_at`, `last_apply_id`. A unique index on `(tenant_id, module_id)` keeps one install per module (R4). `GET /api/tenant-modules` and `/{id}` need `VIEW_SETUP`. They list the tenant's installs sorted by `moduleId`, with `filter[moduleId]`, `filter[status]` and `filter[enabled]`, and spec p2/40's paging. `PATCH /{id}` takes `enabled` only and needs `MANAGE_MODULES`. Any other attribute in a `PATCH` is `400 immutable` at its pointer. There is no `POST` or `DELETE`: install and uninstall go through a plan and an apply (C2, C3), and either method answers `405`. | yes | Rule 2. One resource for the install, read by the setup views (slice 09) and every later slice. The reference's install `POST` re-fetched and re-planned in one call (`ES:121-144`), so the bytes and the plan an admin reviewed could differ from what it installed |
| C2 | **The plan** (`POST /api/tenant-module-plans`, document: Annex B). The body names `operation` (`install`, `upgrade`, `uninstall`). An `install` names the relationship `moduleVersion`. An `upgrade` names `tenantModule` and the target `moduleVersion`. An `uninstall` names `tenantModule` and takes `removeData` (default `false`, C28). The answer is `200`, type `tenant-module-plans`, `id` = the digest, `Cache-Control: private, no-store`, no `Location`, as spec p2/31 R25. The plan reads under spec p2/31 R10's snapshot program: no row, history, outbox or cache change, and no write lock. Admission is `VIEW_SETUP` (spec p2/31 R11), so a read-only admin and a PAT may plan. The plan of a version the caller cannot see is `404`. An install of a module the tenant already has is `409 MODULE_ALREADY_INSTALLED` with `meta.tenantModule`. An upgrade to another module's version is `422 MODULE_ID_MISMATCH`. A `system`- or `platform`-tier version is platform-scoped (spec p4/01 C4), not a tenant install: `422 TIER_NOT_ALLOWED`. A withdrawn registry version is `409 MODULE_VERSION_WITHDRAWN`. An install by URL is two requests: the fetch (spec p4/01 C16), then the plan of the stored version. | yes | R1, R2, R17. The plan is the apply's own computation, so "what you saw" and "what ran" are the same code |
| C3 | **The apply** (`POST /api/tenant-module-applies`). The body repeats the plan request and adds `planDigest` (required) and `allowDestructive` (default `false`). A committed apply answers `201` with `Location` and the `tenant-module-applies` row (Annex A): the operation, the module and both versions, the digest, the consented grants, egress hosts, credential reads, capabilities and package counts, `widened`, `removeData`, `allowDestructive`, the actor and `createdAt`. That row is the consent record. It is a read-only log collection: `GET /api/tenant-module-applies` and `/{id}` need `VIEW_SETUP`, newest first, `filter[moduleId]`, `filter[operation]`. No route edits or deletes one, and spec p3/04's retention does not purge it. An apply of an empty plan (an upgrade to the installed version) writes nothing and answers `200` with `meta.outcome: "no-changes"`, as spec p2/31 R38. A refused apply leaves no row. It writes the audit event `tenant-module.apply-refused` in its own transaction, best effort (C32). | yes | The reference kept no record of what an admin consented to: `installed_by` only, never updated by an upgrade (`W/module/JdbcModuleStore.java:36-45`, `:158-166`) |
| C4 | **Who may do what.** Plan: `VIEW_SETUP`. Apply: an active, non-portal user with `MANAGE_MODULES` and `CUSTOMIZE_APPLICATION`. `MANAGE_MODULES` is spec p4/01 C18's (setup-grade). This slice sets its `serviceGrantable` to `false`, so no module can install, upgrade or remove modules. Every apply needs a signed-in session (`amr` `oidc`). The edge route of `POST /api/tenant-module-applies` is tagged `session-only`, and core checks it again, answering `403 MODULE_CONSENT_NEEDS_SESSION`. `PATCH {enabled: true}` needs the same session, checked by core with the same code. `PATCH {enabled: false}` admits a PAT: disable is a kill switch, and automation may need to pull it. A principal token (`amr` `service`) is bound like a PAT (spec p4/02 C18), and no principal holds `MANAGE_MODULES`. | yes | Consent is a person's act (README design call 4). A PAT that leaked must not be able to grant a module access to the tenant's data, or revive one an admin disabled. Spec p2/31 R50's approvals could later let CI apply a person's approved digest (D6) |

### The plan

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C5 | **What a plan shows** (Annex B). `consent`: the grants with their flags (`setupGrade`, and `dataWide` for `VIEW_ALL_DATA` and `MODIFY_ALL_DATA`), each capability (C10), the egress hosts with the base URL's host first, the credential reads (`CREDENTIAL_MISSING` is a warning when the tenant has no credential of that key), the required ports, the UI bundle and how it will run (`same-origin` for a `platform`-source version, `isolated` for a `tenant`-source one, slices 08 and 14), and on an upgrade `widened` (C25). `package`: the steps by type and key with their decision (C7), the rows adopted and kept, and on an uninstall the rows removed and kept with their reason. `access`: spec p2/31 R21's section for the package's grant rows. `destructive`: every step that loses tenant state (spec p2/31 R18). `blockers` and `warnings`: each a `{code, detail, pointer?, meta?}`. A finding about the manifest has `pointer` into it (`/permissions/objects/0/collection`). A finding about a package row has `meta.type`, `meta.key` and `meta.file` (the package path), and a conflict adds `meta.owner`. `settings` is empty until slice 04 adds module settings (X3). | yes | R1, R11, R13; README row 03 ("egress hosts, credential reads, required ports, settings") |
| C6 | **The package is applied as a tree, merged.** Each `records/<type>.json` file of the package is the items of config type `<type>` (spec p2/08) in item form, keyed by natural key. The apply compares them with the tenant's rows through spec p2/31's engine in `merge` mode, with the install's package key in place of a bundle's (`core_config::plan::compute`'s `Inputs.bundle`, given a `module:<id>` installation). References resolve against the package and the tenant (spec p2/31 R8): a missing target is `REFERENCE_UNRESOLVED`, a blocker naming the file and the key. | yes (the plan's steps) | README design call 1. One engine, so module rows get the validators, quotas, history and events every config write gets |
| C7 | **What a module package may write.** A tree-writable config type is written as `Actor::User`, the consenting admin, with the admin's request evidence (spec p2/31 R33): the admin's own authority bounds every package write, and spec p2/31's access section, `selfLockout` and `runAs` bounds (spec p3/06 C17) apply unchanged. A read-only catalog type is writable only if its definition sets `moduleEntries: true` (a new collection attribute, default `false`). Its rows are written as `PlatformWriter::MODULE_HOST`, with `owner` `module:<id>`. This slice sets it on `permissions` only. Each later slice sets it on the catalog it gives behavior: `flow-tools` and `job-types` (04), `credential-types` (04), `event-types` (05), `components` (08). A permission a module defines has `dataActions: []`, no `copies`, `platformOnly: false` and `serviceGrantable: true`; anything else is the blocker `MODULE_PERMISSION_NOT_ALLOWED` at its key. A grant row of the package (the `profile-*-permissions` types) may grant only a permission the package defines, on a collection or field the package creates. Any other grant row is the blocker `MODULE_GRANT_NOT_OWN`. Refused with the blocker `PACKAGE_TYPE_NOT_ALLOWED`: `collections/*.json` (system collection definitions: the distribution's only), records of a user collection (no data seeds: a module writes its data through the API as its principal), and a read-only catalog without `moduleEntries`. `platform/*.json` and `route-policies.cedar` cannot reach a tenant-tier package (spec p4/01 C8). | yes | Rule 1: which catalogs a module may extend is data on the catalog. A module permission with data actions would grant data access on every collection to whichever profile holds it, and a grant row on a core permission would change the tenant's own access model. Neither is a module's to change, so only the module's own permissions and collections reach the tenant's profiles, and the access section shows them |
| C8 | **Adopt, never overwrite, never take another owner's row.** Each item's decision is spec p2/36's `provenance::decide`. Absent: `create` (ownership `CREATED`). Present with no package provenance: `adopt` (ownership `ADOPTED`, the row unchanged, `content_hash` the current content), listed in the plan and the consent with the warning `ADOPTED`. Present with this install's provenance: `update` when unedited, `keep-modified` when the tenant edited it (C24). A row whose provenance is another package (`core`, `bundle:<name>`, another `module:<id>`) is the blocker `MODULE_PACKAGE_CONFLICT` naming the owner. | yes | R5. The reference adopted silently and kept no hash, so it could not tell an edit later (`PS:44-66`) |
| C9 | **Grants are checked against the tenant and bound by the consenting admin.** Each declared name resolves in the tenant's `permissions` catalog, collections and fields, or in the package's own rows. Otherwise the blocker is `PERMISSION_UNKNOWN`, `COLLECTION_UNKNOWN` or `FIELD_UNKNOWN`, at the name's pointer. A permission with `serviceGrantable: false` is `PERMISSION_NOT_GRANTABLE`, and `create`, `edit` or `delete` on a system collection is `SYSTEM_COLLECTION_WRITE` at the entry's `actions` (spec p4/02 C15a). The bound is checked for the applying caller, against the tenant's compiled Cedar bundle (spec p2/14), except for permissions and collections the same package adds: (a) each system permission, held by grant; (b) each object action, held through an object grant or a data action; (c) a field the caller cannot read (`HIDDEN` for the caller, spec p2/24) is `HIDDEN` for the principal; (d) on a collection where the principal gets `create` or `edit`, a field the caller cannot write is `READ_ONLY` or `HIDDEN` for the principal. Each failure is the blocker `CONSENT_EXCEEDS_CALLER` with `meta.grant`. The bound depends on the caller, so it is not in the digest. A plan reports it for the planning caller, and the apply checks it again for its own, as spec p2/31 R49 does for settings. | yes | Spec p4/02 C15a, X2; README design call 4. An admin cannot hand a module more than the admin could do. The reference granted the manifest's permissions without any bound (`.claude/docs/concerns.md:529-550`) |
| C10 | **Capabilities go through contributors.** A contributor is core code wired explicitly in `core_modules::contributors()` (an ordered list, rule 6). It turns one manifest list into tenant state. It has a plan hook (blockers, warnings and consent entries) and an apply hook, which runs in the apply's transaction for install, upgrade, enable, disable and uninstall. Spec p4/11's wasm bindings (`hooks`, `validators`, `wasmComponents`) are the first. A manifest list whose contributor is not built yet is the blocker `MODULE_CAPABILITY_UNSUPPORTED`, which names the list: `actions`, `jobs` (slice 04); `subscriptions` (05); the package's `routes.json` (06); `provides` (07); `ui` (08 for a `platform`-source version, 14 for a `tenant`-source one). `egress` and `credentials` are consent items, not contributors: they are shown, consented and stored on the apply row, and slice 04 enforces them. `requires` is checked here (C12). Each slice that adds a contributor lifts its blocker in the same PR. | yes | README design calls 1 and 5: each capability runs on an engine that already exists, and the install never claims a capability nothing runs. An install whose UI or actions silently did nothing would pass consent for work that never happens |
| C11 | **Wasm checks** (spec p4/11 → Install checks). The plan of an install or upgrade runs `core_wasm::check` on every component the version pins, and `extensions::check_declarations(tx, install)` for the tenant checks. Each failure is a blocker with its code (`WASM_COMPONENT_INVALID`, `WASM_WORLD_UNSUPPORTED`, `WASM_WORLD_MISMATCH`, `WASM_IMPORT_NOT_ALLOWED`, `WASM_CAPABILITY_LIMIT`, `WASM_DECLARATION_INVALID`), a pointer into the manifest and spec p4/11's detail. For each hook and validator, the consent shows its kind, collections, events or operations, `reads` and `writes`. A capability with `reads` carries spec p4/11's disclosure: "This module's messages may include what it reads from: …". A capability bound to a collection where guests may create or edit carries `guestWritable: true` and states it explicitly. | yes | Spec p4/11's hand-offs |
| C12 | **Required ports.** Each `requires` entry that is not `optional` needs a provider of the port at the version or later: the `provides` of an enabled install of the tenant, or of a distribution version (spec p4/01 C22). None is the blocker `PORT_UNAVAILABLE`, at `/requires/<n>`. An optional port without a provider is the warning `PORT_UNAVAILABLE`. Brokering and `PORT_CONFLICT` are slice 07's. | yes | README row 07: install blocks on an unmet required port |
| C13 | **The digest.** SHA-256 over the domain `kn-module-plan\0v1\0` and RFC 8785 canonical JSON of `{tenantId, operation, version: {id, manifestSha256, packageSha256} or null, install: {id, version, enabled, grantsDigest} or null, removeData, consent, steps, access, destructive, blockers}`, without the caller-bound blockers (C9) and without `warnings` text. A step holds the action, type, key, decision and the hash of the desired item form, as spec p2/31 R24's. Any change to the version, the install's state or the tenant's affected rows changes the digest. | yes | R3. The version is pinned by digest (spec p4/01 C10), so the reference's second manifest fetch is gone |

### The apply

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C14 | **One transaction, one order.** (1) Admission (C4). (2) The version and its blobs are read: a tenant version in a `TenantTx`, a registry version through spec p4/01's labelled read `module-registry-read`. A withdrawn registry version is `409 MODULE_VERSION_WITHDRAWN`. `core_wasm::check` runs on the components here, before any lock. (3) One `TenantTx` takes spec p2/31's locks in its order (catalog guard, tenant guard, UI fence, metadata fence, admin lock) under `config.apply.lock-timeout-ms` (`503 SCHEMA_BUSY` with `Retry-After`, spec p2/31 R41), and the install row `FOR UPDATE`. (4) It recomputes the plan and compares digests: a difference is `409 PLAN_STALE` with `meta.currentPlanDigest`. (5) Blockers, the caller's included, are `409 PLAN_BLOCKED` with `meta.blockers`. A destructive step without `allowDestructive` is `409 DESTRUCTIVE_NOT_ALLOWED` with `meta.steps`. (6) The writes, in this order: the install row; the package steps (C7, C8); the principal (C17); the package's provenance rows (`package_resource` per row, `package_install` with the version and package digest); the contributors (C18); the quota counter (C20); the apply row; the audit event; the config event (C19); the notice job (C22). (7) Spec p2/31 R37's convergence pass and the security commit check (`check_security_commit`, last administrator). Then commit. Any refusal, timeout or crash leaves the tenant as it was, DDL included (spec p2/31 R36), and the deadline is `config.apply.deadline-seconds`. | yes | The reference installed step by step with no transaction and left a half-provisioned `FAILED` install on any error (`ES:232-295`, `:333-340`) |
| C15 | **History.** Each package write's history row has `change_source = 'APPLY'` and `apply_id` the module apply's id (spec p2/31 R34). A `record_version.apply_id` resolves in `config-applies` or `tenant-module-applies` (UUIDv7, one id space). | yes (history) | One history model |
| C16 | **Provenance `module:<id>@<version>`** is `package_key` `module:<id>` and `package_version` `<version>` on every `package_resource` row, and `package_install` holds the installed version and `package_hash` (the version's `packageSha256`). Unedited module rows are package rows: a tenant's config plan never names them, and they are not in the tenant's export (spec p2/31 R14). Their `config-items` `provenance` (spec p2/08) reads `module:<id>`. An edited one is the tenant's change to a package row, as for core's. | yes (export, plans) | One provenance model for core, bundles and modules |
| C17 | **The principal** (spec p4/02 C16). Install calls `create(install, displayName, grants)` after the package steps, so the collections and permissions it names exist. `displayName` is the manifest's `name`. The grants are the consented ones plus `API_ACCESS`. The install row's `principal_id` is the foreign key. An upgrade calls `set_grants` with the new version's grants in the same transaction. A disabled install's principal is suspended (C23). | yes | R6, R10 |
| C18 | **Wasm bindings** (spec p4/11 → bindings). For an enabled install, the contributor writes one `module_wasm_binding` row per wasm capability, with provenance `module:<id>@<version>`. It bumps `definition::bump_version` on each bound collection (for `*`, every user collection of the tenant). Upgrade rewrites the rows. Disable and uninstall delete them, and uninstall does so first, before any package removal. | yes | Spec p4/11's hand-off |
| C19 | **The config event.** Every apply and every enable or disable emits `kn.config.tenant-modules.changed.<tenantId>` through the outbox (spec p1/05's Phase 4 name). `UserCollections`' `ConfigChanged` handler reloads on it (spec p4/11), and each later slice's cache of installs reloads only there (rule 3). | no | R16; rule 3 |
| C20 | **Quota.** `quota.module-installs` (spec p2/06, per tenant, counter `count` of `tenant_module` rows, default 25) is checked by the install's write. At the limit, the plan has the blocker `QUOTA_EXCEEDED` and the apply is `409 QUOTA_EXCEEDED`. | yes | Bounded state per tenant; the reference had no limit |

### State and notices

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C21 | **`status` is derived, never stored.** `disabled` when `enabled` is false. Otherwise `failed` when `lastError` is set. Otherwise `active` when the version has no `baseUrl` (a wasm-only or package-only module) or `acknowledgedVersion` equals `version`. Otherwise `pending`. Slices 04 and 05 call only `active` installs. Wasm bindings run while `pending`: they need nothing from the module's server. `health` is slice 04's own attribute. `lastError` is `{code, detail, at}`, with no response body. | yes | The reference stored `INSTALLING`, `ACTIVE`, `FAILED`, `DISABLED` and `DEGRADED` and lost writes between them: a failed upgrade retried ran as installed (`ES:188`, `:258`), an upgrade re-enabled a disabled module (`ES:289`), and a failed install disabled and enabled again turned `ACTIVE` without the module ever accepting it (`ES:177-184`) |
| C22 | **Lifecycle notices** (Annex C). Each install, upgrade, enable, disable and uninstall of an install with a `baseUrl` increments `notice_sequence` and enqueues one queue job, `modules.lifecycle-notice` (kn-jobs, spec p3/01), in the apply's or the change's `TenantTx`. Commit and notice are therefore one (rule 8). The job sends `POST {baseUrl}/lifecycle` through spec p4/02's call client (C11 there), with `Idempotency-Key` the notice's id and the deadline `modules.notices.timeout-ms`. The principal token rides only on `installed`, `upgraded` and `enabled`. Notices of one install settle in `sequence` order: a job whose predecessor has not settled waits for it. A `2xx` settles the notice. For `installed` or `upgraded`, it sets `acknowledged_version` by compare-and-set on the version the notice named; it never touches `enabled`. `408`, `425`, `429`, `5xx`, a timeout, a connection failure and spec p4/02's transient codes are retried with backoff (`modules.notices.backoff-seconds`, doubling, at most `modules.notices.max-attempts`). Any other answer, or the last attempt, settles it as failed. For `installed` or `upgraded` the install gets `lastError` (`MODULE_NOTICE_REFUSED` or `MODULE_NOTICE_UNDELIVERED`), so it is `failed`. For the others, the failure is logged, counted and audited (`tenant-module.notice-failed`). Holds: an `installed` or `upgraded` notice of a disabled install settles without a call, and enable sends it instead of `enabled`. `enabled` and `disabled` go only to a module that acknowledged a version. `uninstalled` goes only to one that did, and its job payload carries what the call needs, since the row is gone. `delivered_sequence` is the last settled notice. | yes (modules, `status`) | R7. The reference called the module synchronously inside the install request, with no retry, and failed or half-applied on a slow module (`HC:61-62`; `ES:281-287`). A queue job is the platform's one retry engine (README design call 5) and needs no outbox hop, since it is a row in the same transaction |
| C23 | **Enable and disable** take C14's locks. **Disable** (`PATCH {enabled: false}`) always succeeds unless a lock times out. It sets `enabled`, suspends the principal (spec p4/02 `suspend`, which ends its tokens, C24 there), deletes the bindings, emits the config event, enqueues `disabled` and audits. **Enable** (`PATCH {enabled: true}`) first reruns the checks that depend on the tenant: `extensions::check_declarations`, the capability limits, the required ports, and the consent bound (C9) for the enabling caller. Any failure is `409 MODULE_ENABLE_BLOCKED` with `meta.blockers`, and nothing changes. Then it resumes the principal, rewrites the bindings, clears `lastError`, enqueues `enabled` (or the held `installed` or `upgraded`, C22) and audits. Enabling a `failed` install that is already enabled is the retry (R9): it clears `lastError` and enqueues its `installed` or `upgraded` notice again. Enabling an install that is `active` or `pending` changes nothing and answers `200`. | yes | R8, R9. The reference's disable left the principal's token alive (spec p4/02 C24), and its enable checked nothing (`ES:177-184`) |

### Upgrade

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C24 | **An upgrade plans the new package against provenance.** For each item of the new package, `provenance::decide`: unedited rows are updated, edited rows are kept (`keep-modified`, warning `KEPT_TENANT_EDIT` with the pointers that differ), rows the tenant deleted stay deleted (`keep-deleted`, warning `KEPT_TENANT_DELETE`), and new rows are created or adopted (C8). The kept rows' provenance moves to the new version with their recorded hash unchanged, so a later upgrade still sees the edit. A row of the old package that the new one drops follows `provenance::removal`: a `CREATED` row the tenant did not edit is deleted (a destructive step), unless it holds data or a surviving row references it (C28's reasons). Any other dropped row is orphaned: its provenance row is deleted, so the row becomes the tenant's (warning `ORPHANED`). The upgrade reruns C9–C12 for the new version. A disabled install stays disabled and gets no bindings. Its `upgraded` notice is held until it is enabled. | yes | R10. The reference's upgrade never updated a provisioned row (`MP:125`, `:169`, `:182`), so upgrades fixed nothing in the tenant, and it only listed the rows the new version dropped (`PL:488-502`) |
| C25 | **Widening asks for consent again.** The plan's `consent.widened` lists each widening: an added system permission or object action; a field whose visibility relaxes (`HIDDEN` to `READ_ONLY`, either to none); a new capability, or a capability's new collection, event, operation, `reads` or `writes`; a new egress host, credential read or required port; a new UI bundle; and a `source` change (a tenant version to a registry one, or back), since it changes how the UI runs. The upgrade's apply is the consent. C9's bound applies to the widened grants only, so an admin may apply a narrowing or unchanged upgrade without holding grants another admin consented to. Until the upgrade applies, the install runs the old version with the old grants. Nothing upgrades on its own. The apply row records `widened`. | yes | R11; README design call 4 ("An upgrade that widens them asks again; until then the old grants hold"). The reference showed a banner and applied the new grants anyway (`PL:447-451`) |
| C26 | **Versions.** An upgrade's target is a version of the same module id with a higher semantic version: lower is the blocker `MODULE_DOWNGRADE_NOT_ALLOWED`, and the same version is an empty plan. Its source may differ (C25). A registry version that is withdrawn after an install keeps serving that install. Neither the plan nor the apply re-reads `withdrawn` for the installed version, and an upgrade to a withdrawn version is `409 MODULE_VERSION_WITHDRAWN`. Deleting a version an install uses is refused by the foreign key: `409 MODULE_VERSION_IN_USE` with `meta.tenantModule` for a tenant's own version (spec p4/01 C16's `DELETE`), and `meta.installs` (a count, no tenant id) for a registry version. | yes | R12. A rollback is a new version with the old content: the module's own data migrations only run forward. A withdrawal stops new installs and must not break running ones |

### Uninstall

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C27 | **The uninstall plan** decides each row of the package key with `provenance::removal`, in the desired graph (spec p2/31 R19), iterated until nothing changes. A `CREATED` row the tenant did not edit is removed, unless it is kept. Every other row is kept, and the plan says why: `adopted`, `modified`, `unverifiable` (no hash), `has-data` (a collection with records, or a field with a value in any record, while `removeData` is `false`), or `in-use` (a row that survives the plan references it with a restricting edge). A kept row's provenance row is deleted, so it becomes the tenant's. A removed permission takes its grant rows with it, listed as cascade members in the access section. Every removal is a destructive step (spec p2/31 R18), so an uninstall that removes a row needs `allowDestructive`. `package.dataStays` lists the collections kept for their data, and says that records the module wrote through the API into collections it did not create are tenant data and stay. | yes | R13. The reference counted the rows it could not inspect as holding data (`UN:197-201`) and re-decided at apply what the plan had shown (`MC:301-312`) |
| C28 | **`removeData: true`** removes the collections and fields the module created, with their data, unless another reason keeps them. Each is a destructive step that also lists its record count, and the apply needs `allowDestructive` as for any removal (C27). | yes | R13 (`purgeData`) |
| C29 | **The uninstall apply**, in C14's transaction: delete the bindings first (spec p4/11); run each contributor's uninstall hook; apply the removals as `PlatformWriter::MODULE_HOST` with `change_source = 'APPLY'` (no hook runs, spec p4/11 `runs_bindings`); delete the kept rows' provenance; delete `package_install`; clear the principal's grants (`set_grants(principal, [])`) and `retire` it; delete the install row; write the apply row and audit; emit the config event; enqueue `uninstalled`. A provider of a port that an enabled install requires cannot be uninstalled: the blocker `MODULE_PORT_IN_USE` names the dependants. Disable is not refused for that reason: it is a kill switch. | yes | R14, R15. The reference deleted the install first and its rows after, outside one transaction, and kept a failed uninstall half-done (`ES:208-228`; `.claude/docs/concerns.md:571-574`) |

### Concurrency, audit, metrics, settings

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C30 | **Concurrency.** Two applies for one tenant serialize on the tenant guard (C14). The second recomputes against the first's result: an install of a module just installed is `409 MODULE_ALREADY_INSTALLED`, and an upgrade, uninstall, enable or disable that ran in between makes the plan `409 PLAN_STALE`. The unique index is the last line. Its violation is mapped to `MODULE_ALREADY_INSTALLED`, never a `500`. A plan against a version that is withdrawn or deleted before the apply is refused at C14 (2) or by the foreign key. A notice job never holds a database lock across its HTTP call: it reads the install, calls, then settles in a new transaction with a compare-and-set. | yes | The reference answered a duplicate install with `500` (`MC:346-349`), and its last write won on concurrent changes |
| C31 | **Audit** (spec p2/11): security `event-types` rows, category `module`, each with the install as its target (`targetId`). `tenant-module.installed` (module, version, source, origin, apply id, grants, egress hosts, credential reads); `.upgraded` (from, to, `widened`, grants added and removed); `.enabled`; `.disabled`; `.uninstalled` (`removeData`, removed and kept counts); `.failed` (the notice code); `.notice-failed` (event, code); `.apply-refused` (operation, module, digest, code). Spec p4/02's `module-principal.*` entries are written by its functions in the same transaction. | yes (audit log) | The reference audited none of these |
| C32 | **Metrics.** `kn_module_applies_total{operation,outcome}`, `kn_module_lifecycle_notices_total{event,outcome}` (`acknowledged`, `refused`, `retried`, `undelivered`, `held`), `kn_module_installs{status}` (a gauge per tenant tier, never per tenant id). | no | Operations |
| C33 | **Settings** (rule 1; Annex E). `modules.notices.timeout-ms`, `modules.notices.max-attempts`, `modules.notices.backoff-seconds` (platform scope, guard settings), and the quota `quota.module-installs`. The locks and the deadline are spec p2/31's `config.apply.lock-timeout-ms` and `config.apply.deadline-seconds`. | yes | Rule 1 |

## 4. Not ported

| What | Why (dead / stub / unused / reference bug) | Evidence |
|---|---|---|
| Re-fetching the manifest at plan and at install, and the `planHash` of two fetches | spec p4/01 C10: one fetch, pinned; C13's digest covers the stored version | `ES:121-125`, `:351-359` |
| The synchronous `installed` call inside the install request, failure leaving the install half-provisioned | C14, C22 (a §3 change) | `ES:281-287`, `:333-340` |
| Stored `INSTALLING` and `DEGRADED` statuses, and the reconcile scheduler | C21 derives the status; health is slice 04's (README → Cut or merged) | `MIG/V225__*.sql:73-75`; `W/module/ExternalModuleReconcileScheduler.java:43-60` |
| An upgrade that re-enabled a disabled module, a failed upgrade retried as an install, a failed install re-`POST`ed as `NO_OP`, disable and enable turning a failed install `ACTIVE` | reference bugs, fixed by C21–C23 (§3 changes) | `ES:289`, `ES:188`, `:258`, `ES:126-128`, `ES:177-184` |
| An uninstall without a plan hash that removed nothing, and an apply that re-decided | C27–C29: the digest binds the removals | `MC:301-316` |
| A duplicate install answered `500` | C30 | `MC:346-349` |
| `/kelta/v1/lifecycle` and the v1 notice body with `settings: null` | C22, Annex C (`/lifecycle` under the base URL); settings are slice 04's | `HC:47`, `:127-149`; `ES:283-284` |
| Per-install settings objects | slice 04 (README → Cut or merged) | `MIG/V221__*.sql:20` |

## 5. Open questions

None for Craig. Q1 and Q2 settle the product calls. Design calls this spec makes, open to review:

- **D1. Plans and applies are operations, not a `POST` or `DELETE` of `tenant-modules`.** An install
  carries consent to a digest, and an uninstall carries destructive consent, so neither is a plain
  create or delete. Spec p2/31's shape (a plan resource that is never stored, an apply resource
  that is the log) is the one an admin and a CLI already know, and one apply route serves all three
  operations.
- **D2. Writes as the consenting admin, catalogs as the module host.** Spec p2/31 writes as the
  caller so the caller's authority bounds the tree. A module package is the same case: the admin is
  the one deciding. Read-only catalogs need a platform writer, because no user writes them. The
  `moduleEntries` flag keeps which catalogs a module may extend as data.
- **D3. Notices on the job queue, not a stream consumer.** A queue job is inserted in the apply's
  transaction, so there is no outbox hop to lose, and the queue already has leases, backoff,
  timeouts and per-tenant fairness (spec p3/01). Ordering per install is a sequence check in the
  job. Slice 05's event deliveries are work consumers, because they fan out from streams that exist.
- **D4. No consent narrowing.** The admin approves all of the version's grants or none (spec p4/02
  C15a). A narrowed install would look healthy while calls failed.
- **D5. Unsupported lists block the install.** An install whose actions, subscriptions, routes or UI
  nothing runs yet would pass consent for work that never happens, and a later slice would then
  turn it on without consent. Each slice lifts its own blocker.
- **D6. Installs are not in the config tree in Phase 4.** An install is a person's consent, per
  environment, to a version fetched by URL, and it creates a principal. A tenant tree that uses a
  module's rows (a view placing its component, a flow calling its action) resolves only where the
  module is installed: a plan elsewhere answers `REFERENCE_UNRESOLVED` naming the module's row.
  Promoting installs through git (a `tenant-modules` tree type applied under spec p2/31 R50's
  person-approved digest) is a later slice if tenants need it.
- **D7. A downgrade is refused.** Module data migrations run forward. Rolling back is a new version.
- **D8. An install keeps its version after a withdrawal.** Withdrawal stops new installs and upgrades
  (spec p4/01). Breaking running installs is the operator's decision, by an upgrade or an uninstall,
  not a side effect.

Hand-offs to other slices (each slice's spec answers its own):

- **X1. Slice 04** adds the `actions` and `jobs` contributors, `health`, and enforcement of the
  consented `egress` and `credentials`. It calls only `active` installs and reads their consented
  egress hosts and credential reads from the install's last apply. Its credential read of a
  disabled install is refused.
- **X2. Slice 05** adds the `subscriptions` contributor. Its consumer delivers only to `active`
  installs.
- **X3. Slice 04** adds module setting definitions and fills the plan's `settings` section with
  them and the tenant's values.
- **X4. Slice 06** adds the `routes.json` contributor: `edge_route` rows owned by `module:<id>`,
  written by the apply, and deleted by disable and uninstall.
- **X5. Slice 07** adds the `provides` contributor, `PORT_CONFLICT`, and brokering. Its port call
  needs both installs `active`.
- **X6. Slices 08 and 14** add the `ui` contributor for `platform`-source and `tenant`-source
  versions. The consent's `ui.runs` tells which.
- **X7. Slice 09** builds the pages from these resources: the plan's sections, the consent dialog
  (flags, disclosures, `widened`) and the apply log.
- **X8. Spec p2/20 annex step 3** (export's package check) compares a module's package rows with the
  stored version of the install, not with core's binary. `core_metadata::packaged` (reset,
  `packageUpdate`, safe mode) reads an installed module's package document from its stored
  version.
- **X9. Phase 7** (`kn-migrate-from-kelta`): today's `tenant_module` rows become installs of fetched
  versions. Today's `module_provisioned_resource` rows become `package_resource` rows, `CREATED` or
  `ADOPTED`, with the current content hash. The migration writes no consent record; the first
  upgrade asks for one.

## 6. Test map

### Black-box (`acceptance/modules/tests/install-consent.spec.ts`, `forSlice('p4/03')`)

The cases serve module versions from the suite's module fixture (`support/modules.ts`
`publishModule`), fetch them by URL (spec p4/01), and install them through `support/installs.ts`,
which this slice fills. A module with a base URL answers its notices from a handler the case gives.

| Rule | Test |
|---|---|
| R1, C2, C5 | `install-consent.spec.ts › a plan lists the grants, egress hosts, credential reads and package steps and writes nothing` |
| C2, C13 | `install-consent.spec.ts › a plan is not stored and its id is its digest` |
| R18, C4 | `install-consent.spec.ts › a member cannot plan, apply or change an install, and anonymous is 401` |
| C4 | `install-consent.spec.ts › a personal access token may plan and disable but not install, enable or uninstall` |
| C2 | `install-consent.spec.ts › a distribution version is not a tenant install` |
| C9 | `install-consent.spec.ts › an unknown or ungrantable name, and a write on a system collection, are blockers at their pointers` |
| C9 | `install-consent.spec.ts › a field hidden from the admin must be hidden from the principal` |
| C7 | `install-consent.spec.ts › a package of a system collection or of record data is not allowed` |
| C7 | `install-consent.spec.ts › a module permission with data actions and a grant of a core permission are blockers` |
| C8 | `install-consent.spec.ts › a row another package owns is a conflict` |
| R3, C14 | `install-consent.spec.ts › an apply with another digest is PLAN_STALE with the current one` |
| R2, C14 | `install-consent.spec.ts › an apply of a blocked plan is PLAN_BLOCKED` |
| R5, R6, C3, C14, C16, C17 | `install-consent.spec.ts › an install creates the install, its principal, its package rows and its consent record` |
| R5, C8, C27 | `install-consent.spec.ts › an existing tenant collection is adopted, never changed, and kept at uninstall` |
| R4, C30 | `install-consent.spec.ts › a second install of the module is refused, and two concurrent applies install it once` |
| R7, C21, C22 | `install-consent.spec.ts › the installed notice carries the principal token and the install turns active on 2xx` |
| C21, C22 | `install-consent.spec.ts › a module without a base URL is active at once and gets no notice` |
| C22 | `install-consent.spec.ts › a module that is down gets its notice retried` |
| R7, R9, C21, C23 | `install-consent.spec.ts › a refused notice leaves the install failed, and enable retries it` |
| R8, C23 | `install-consent.spec.ts › disable is immediate and sends a disabled notice without a token` |
| C23 | `install-consent.spec.ts › enable reruns the consent bound and refuses a caller who no longer holds a grant` |
| R10, C24 | `install-consent.spec.ts › an upgrade updates unedited rows and keeps the tenant's edits` |
| C24 | `install-consent.spec.ts › an upgrade deletes an unedited row it drops and orphans an edited one` |
| R11, C25 | `install-consent.spec.ts › a widening upgrade is flagged, and the old grants hold until it applies` |
| R12, C26 | `install-consent.spec.ts › a downgrade is a blocker and the same version is an empty plan` |
| C21, C24 | `install-consent.spec.ts › an upgrade of a disabled install keeps it disabled and holds its notice` |
| R13, C27 | `install-consent.spec.ts › the uninstall plan lists what is removed and what stays` |
| C28 | `install-consent.spec.ts › removing the module's data needs allowDestructive` |
| R14, R15, C29 | `install-consent.spec.ts › uninstall removes the package rows, retires the principal and sends a tokenless uninstalled notice` |
| C26 | `install-consent.spec.ts › a stored version an install uses cannot be deleted` |
| C26 | `install-consent.spec.ts › a withdrawn registry version cannot be installed and keeps serving its installs` |
| C31 | `install-consent.spec.ts › each lifecycle change is audited` |
| C1 | `install-consent.spec.ts › tenant B sees none of tenant A's installs or applies` |

### Internal (unit and integration tests)

| Rule | Test | Where |
|---|---|---|
| C1 | `core_modules::installs::it::one_install_per_module`, `::version_foreign_keys_restrict`, `::exactly_one_version_column_is_set`; `kn_core::routes::tests::route_table_snapshot` (`core.tenant-modules*`, the apply route `session-only`) | kn-core integration |
| C2, C13 | `core_modules::plan::tests::digest_vectors` (kn-protocol `module-plan-vectors.json`), `::caller_bound_blockers_are_not_in_the_digest`, `::a_plan_writes_nothing` (no row, history, outbox or cache change) | kn-core |
| C4 | `core_modules::api::it::apply_needs_oidc_in_core`, `::enable_needs_oidc_and_disable_admits_a_pat`, `::a_principal_never_holds_manage_modules`; `kn_edge_core::policies::pat_and_missing_amr_are_refused_on_session_only` (existing, now for the apply route) | kn-core, kn-edge |
| C6, C7 | `core_modules::package::tests::records_files_are_config_items`, `::module_entries_flag_decides_catalog_writes`, `::module_permissions_have_no_data_actions_or_copies`, `::grant_rows_name_only_own_permissions_and_collections`, `::collections_files_and_record_data_are_refused` | kn-core |
| C7 | `kn_core::modules_it::install::package_writes_run_as_the_admin_and_catalog_rows_as_module_host` (history `actor`, `change_source`, `apply_id`) | kn-core integration |
| C8, C24 | `core_modules::package::tests::decisions_follow_provenance_decide` (create, adopt, update, keep-modified, keep-deleted, conflict per owner kind) | kn-core |
| C9 | `kn_core::authz_it::modules::consent_bound_system_object_and_field_rules`, `::data_actions_cover_object_grants`, `::own_package_permissions_are_exempt`, `::widened_grants_only_are_bound_at_upgrade` | kn-core integration |
| C10 | `core_modules::contributors::tests::unsupported_lists_are_blockers_naming_the_list`, `::contributors_run_in_order_for_each_operation`, `::egress_and_credentials_are_consent_items` | kn-core |
| C11 | `kn_core::modules_it::install::wasm_checks_are_blockers`, `::enable_reruns_check_declarations`, `::consent_states_reads_disclosure_and_guest_writable` | kn-core integration |
| C12 | `core_modules::plan::tests::required_port_needs_an_enabled_or_distribution_provider` | kn-core |
| C14 | `kn_core::modules_it::install::atomic_on_any_failure` (a failure injected after each write step, DDL included), `::recomputes_under_the_locks`, `::withdrawn_between_plan_and_apply_is_refused`, `::deadline_and_lock_budget_are_enforced`, `::last_admin_check_runs` | kn-core integration |
| C15, C16 | `kn_core::modules_it::install::history_rows_carry_the_apply_id`, `::provenance_rows_record_module_key_version_and_hash`, `::unedited_module_rows_are_outside_config_plans_and_export` | kn-core integration |
| C17 | `kn_core::modules_it::install::principal_created_after_package_with_consented_grants`, `::upgrade_sets_grants_in_the_same_transaction` | kn-core integration |
| C18 | `kn_core::modules_it::install::bindings_written_for_enabled_only_and_collection_versions_bumped`, `::uninstall_deletes_bindings_before_package_rows` | kn-core integration |
| C19 | `kn_core::modules_it::install::config_event_on_every_change`; `core_metadata::collections::it::tenant_modules_changed_reloads_user_collections` | kn-core integration |
| C20 | `kn_core::quota::it::module_installs_quota` | kn-core integration |
| C21 | `core_modules::status::tests::derivation_table` (every combination of `enabled`, `lastError`, `baseUrl`, `acknowledgedVersion`) | kn-core |
| C22 | `kn_core::modules_it::notices::enqueued_in_the_same_transaction`, `::settled_in_sequence_order`, `::transient_answers_retry_with_backoff_until_max_attempts`, `::permanent_answer_fails_installed_and_upgraded_only`, `::ack_is_a_compare_and_set_that_never_touches_enabled`, `::token_only_on_installed_upgraded_enabled`, `::held_while_disabled_and_sent_at_enable`, `::uninstalled_carries_its_payload_after_the_row_is_gone`, `::no_lock_held_across_the_call`, `::timeout_is_enforced` | kn-core integration |
| C23 | `kn_core::modules_it::lifecycle::disable_suspends_deletes_bindings_and_never_needs_the_module`, `::enable_reruns_tenant_checks_and_the_bound`, `::enable_of_failed_requeues_its_notice`, `::enable_of_active_is_a_no_op` | kn-core integration |
| C24, C25 | `core_modules::plan::tests::widening_table` (each widening kind), `::source_change_widens`; `kn_core::modules_it::upgrade::kept_rows_keep_their_recorded_hash`, `::dropped_rows_deleted_or_orphaned`, `::disabled_stays_disabled` | kn-core |
| C26 | `kn_core::modules_it::versions::delete_of_a_version_in_use_is_refused_for_both_stores`, `::withdrawal_keeps_existing_installs`, `::downgrade_is_a_blocker` | kn-core integration |
| C27, C28 | `core_modules::uninstall::tests::removal_reasons` (adopted, modified, unverifiable, has-data, in-use; the fixed point), `::permission_removal_cascades_grants_into_the_access_section`; `kn_core::modules_it::uninstall::remove_data_needs_allow_destructive` | kn-core |
| C29 | `kn_core::modules_it::uninstall::order_and_atomicity`, `::principal_grants_cleared_and_retired`, `::port_provider_in_use_is_a_blocker` | kn-core integration |
| C30 | `kn_core::modules_it::install::two_concurrent_installs_install_once`, `::unique_violation_maps_to_already_installed`, `::upgrade_racing_disable_is_stale` | kn-core integration |
| C31, C32 | `kn_core::modules_it::audit::each_change_is_audited`, `::refused_apply_is_audited_best_effort`; `kn_core::metrics::tests::module_metrics_have_no_tenant_label` | kn-core |
| C33 | `core_settings::seed::tests::module_notice_settings_are_guards` | kn-core |

## 7. Contracts touched

kn-protocol:

- `openapi/core/modules.yaml`: `GET /api/tenant-modules`, `GET|PATCH /api/tenant-modules/{id}`,
  `POST /api/tenant-module-plans`, `POST|GET /api/tenant-module-applies`, `GET
  /api/tenant-module-applies/{id}` (`x-kn-caller: admin`). Schemas
  `schemas/modules/tenant-module.v1.schema.json`, `tenant-module-plan.v1.schema.json`,
  `tenant-module-apply.v1.schema.json` (Annexes A, B).
- `schemas/modules/module-plan-vectors.json`: plans and their digests (C13), with the caller-bound
  blockers left out. `scripts/module-plan-vectors.test.mjs` recomputes them.
- `module/openapi.yaml` (the v2 text slice 01 lands): `POST /lifecycle` (Annex C), the answers and
  what each one does (C22). The draft's `/kelta/v2/lifecycle` path and its `settings` and
  `purgeData` members are cut.
- `schemas/modules/lifecycle-notice.v1.schema.json` (Annex C).
- The `collection-definitions` schema: `moduleEntries` (boolean, default `false`). Core's
  `permissions` definition sets it `true`.
- The `permissions` catalog seed: `MANAGE_MODULES` `serviceGrantable: false`.
- `schemas/events/event-types.v1.yaml`: C31's rows (category `module`).
- `errors.yaml` (Annex D): `MODULE_ALREADY_INSTALLED`, `MODULE_ID_MISMATCH`,
  `MODULE_VERSION_WITHDRAWN`, `MODULE_VERSION_IN_USE`, `MODULE_CONSENT_NEEDS_SESSION`,
  `MODULE_ENABLE_BLOCKED`; the blocker and warning codes; the notice codes.
- Settings: Annex E's definitions in core's package, and the quota `quota.module-installs`.
- Route rows (kn-core's package): `core.tenant-modules`, `core.tenant-module-plans`,
  `core.tenant-module-applies` (`POST` tagged `session-only`), each with spec p2/31 R44's
  `maxBodyBytes` and `timeouts`. The apply route's total timeout covers
  `config.apply.deadline-seconds`.
- The job queue kind `modules.lifecycle-notice` (kn-core's, not a `job-types` entry: it has no
  schedule and no run row).

## 8. Docs to update

- kn-core `CLAUDE.md` (crate map: `core-modules`' install, plan, contributors and notices; security
  paths), `docs/modules.md` (install, consent, upgrade, uninstall, notices, contributors),
  `docs/runbooks/modules.md` (new: a failed install, a stuck notice, an uninstall that keeps rows),
  `docs/errors.md`.
- kn-dev `CLAUDE.md`: rule 10 already lists this slice's paths (kn-core's authz and module-host
  paths: `crates/core-modules/`, `crates/core-api/src/modules/`, `crates/core-wasm/`), so it does not
  change. kn-core's `.github/CODEOWNERS` covers `crates/core-modules/`, `crates/core-authz/` and
  `crates/core-metadata/src/actor.rs`. Specs p4/02 and p4/11 add `crates/core-api/src/modules/` and
  `crates/core-wasm/`; this slice's kn-core PR adds either line that is still missing.
- `acceptance/modules/README.md`: the status line and the inventory table. `support/installs.ts` and
  `support/wasm.ts` follow this spec's routes (this PR).
- Spec p2/31 (a pointer: module applies write `apply_id` and are logged in `tenant-module-applies`),
  spec p2/36 (C5's module uninstall uses `provenance::removal`, here C27), spec p4/02 X2 (the
  `disabled` and `uninstalled` notices are sent after commit, C22), spec p4/01 C16 (the `DELETE`
  refusal's `meta`).
- `inventory/features.yaml`: `core.modules.install-plan` gets this slice's tests; it turns green
  when this slice is built. `core.modules.registry` stays yellow until slice 09. Spec p4/02's rows
  `core.modules.signing-jwks` and `core.modules.service-principals` turn green once their †
  cases run.
- [`README.md`](README.md): row 03's Spec link.
- This status line.

## Annex A — Resources

```json
{
  "jsonapi": { "version": "1.1" },
  "data": {
    "type": "tenant-modules",
    "id": "0193f5b0-1c2d-7e3f-8a4b-5c6d7e8f9a0b",
    "attributes": {
      "moduleId": "acc-example",
      "name": "Example",
      "version": "1.1.0",
      "tier": "tenant",
      "source": "tenant",
      "origin": "fetched",
      "url": "https://modules.example.com/example/1.1.0/kn-module.json",
      "baseUrl": "https://modules.example.com/example/api",
      "enabled": true,
      "status": "active",
      "lastError": null,
      "acknowledgedVersion": "1.1.0",
      "noticeSequence": 3,
      "deliveredSequence": 3,
      "grants": {
        "system": ["API_ACCESS"],
        "objects": [{ "collection": "invoices", "actions": ["read", "create", "edit"] }],
        "fields": [{ "collection": "invoices", "field": "notes", "visibility": "HIDDEN" }]
      },
      "installedAt": "2026-11-11T12:00:00Z",
      "upgradedAt": "2026-11-12T09:30:00Z",
      "updatedAt": "2026-11-12T09:30:02Z"
    },
    "relationships": {
      "moduleVersion": { "data": { "type": "module-versions", "id": "0193f5a2-…" } },
      "principal": { "data": { "type": "users", "id": "0193f5b0-…" } },
      "installedBy": { "data": { "type": "users", "id": "0193e000-…" } },
      "lastApply": { "data": { "type": "tenant-module-applies", "id": "0193f5c1-…" } }
    },
    "links": { "self": "/tenant-a/api/tenant-modules/0193f5b0-1c2d-7e3f-8a4b-5c6d7e8f9a0b" }
  }
}
```

`grants` is the principal's current grants, `API_ACCESS` included. The name, tier, source, origin,
URL and base URL are the installed version's. Every attribute but `enabled` is read-only.

The plan and apply request body:

```json
{
  "data": {
    "type": "tenant-module-applies",
    "attributes": {
      "operation": "upgrade",
      "planDigest": "…64 hex…",
      "allowDestructive": false
    },
    "relationships": {
      "tenantModule": { "data": { "type": "tenant-modules", "id": "0193f5b0-…" } },
      "moduleVersion": { "data": { "type": "module-versions", "id": "0193f6d4-…" } }
    }
  }
}
```

A plan request has type `tenant-module-plans` and no `planDigest` or `allowDestructive`.
`removeData` (uninstall only) is an attribute of both.

A `tenant-module-applies` row: `operation`, `moduleId`, `fromVersion` (null for an install),
`toVersion` (null for an uninstall), `planDigest`, `widened`, `removeData`, `allowDestructive`,
`grants` (the consented grants), `egress`, `credentials`, `capabilities` (each `{kind, key}`),
`counts` (`create`, `update`, `adopt`, `delete`, `keep`, `orphan`), `createdAt`; relationships
`actor` (`users`) and `moduleVersion`, and the attribute `tenantModuleId` (the install may be gone).

## Annex B — The plan document

```json
{
  "data": {
    "type": "tenant-module-plans",
    "id": "…the digest…",
    "attributes": {
      "operation": "install",
      "digest": "…64 hex…",
      "moduleId": "acc-example",
      "fromVersion": null,
      "toVersion": "1.0.0",
      "empty": false,
      "consent": {
        "grants": {
          "system": [{ "name": "API_ACCESS", "setupGrade": false, "dataWide": false, "own": false }],
          "objects": [{ "collection": "invoices", "actions": ["read", "create"], "own": true }],
          "fields": []
        },
        "capabilities": [
          {
            "kind": "hook",
            "key": "stamp",
            "runtime": "wasm",
            "collections": ["invoices"],
            "events": ["beforeCreate"],
            "reads": ["customers"],
            "writes": ["note"],
            "guestWritable": false,
            "disclosure": "This module's messages may include what it reads from: customers."
          }
        ],
        "egress": ["modules.example.com:443"],
        "credentials": [{ "key": "stripe", "type": "api-key", "present": false }],
        "requires": [{ "port": "notify.send", "version": 1, "optional": false, "provider": "kn-notify" }],
        "ui": null,
        "widened": []
      },
      "package": {
        "steps": [
          { "action": "create", "type": "collections", "key": "invoices", "decision": "create" },
          { "action": "create", "type": "permissions", "key": "MANAGE_INVOICES", "decision": "create" }
        ],
        "adopted": [],
        "kept": [],
        "dataStays": null
      },
      "access": [],
      "destructive": [],
      "blockers": [],
      "warnings": [{ "code": "CREDENTIAL_MISSING", "detail": "No credential named stripe yet", "pointer": "/credentials/0" }],
      "settings": []
    }
  }
}
```

`own: true` marks a grant on a permission or collection the package adds. An upgrade's `widened`
holds `{kind, pointer, before, after}` per widening (C25). An uninstall's `package.kept` holds
`{type, key, reason}`, and `dataStays` is `{collections: [names kept for their data], note}`.
`ui` is `{sha256, runs: "same-origin" | "isolated"}` or null.

## Annex C — The lifecycle notice

`POST {baseUrl}/lifecycle`, through spec p4/02's call client, `Content-Type: application/json`,
`Idempotency-Key: <notice id>`.

```json
{
  "event": "upgraded",
  "noticeId": "0193f5d0-…",
  "sequence": 3,
  "installId": "0193f5b0-…",
  "tenantId": "0193e000-…",
  "moduleId": "acc-example",
  "version": "1.1.0",
  "fromVersion": "1.0.0",
  "enabled": true,
  "removeData": null
}
```

- `event` is `installed`, `upgraded`, `enabled`, `disabled` or `uninstalled`. `fromVersion` is set on
  `upgraded`. `removeData` is set on `uninstalled`.
- The principal token (`Kn-Access-Token`, spec p4/02 C21) is sent with `installed`, `upgraded` and
  `enabled` only.
- A module applies a notice whose `sequence` is higher than the last it applied for the install, and
  answers `2xx` to one it already applied. `Idempotency-Key` repeats on a retry.
- Answers: `2xx` acknowledges. `408`, `425`, `429`, `5xx`, a timeout or no connection is retried.
  Any other status refuses. The body of the answer is not read.

## Annex D — Error, blocker and warning codes

| Code | Status | When |
|---|---|---|
| `MODULE_ALREADY_INSTALLED` | 409 | an install of a module the tenant has (`meta.tenantModule`) |
| `MODULE_ID_MISMATCH` | 422 | an upgrade to another module's version |
| `MODULE_VERSION_WITHDRAWN` | 409 | an install of, or upgrade to, a withdrawn registry version |
| `MODULE_VERSION_IN_USE` | 409 | `DELETE` of a version an install uses |
| `MODULE_CONSENT_NEEDS_SESSION` | 403 | an apply, or an enable, without a signed-in session |
| `MODULE_ENABLE_BLOCKED` | 409 | enable whose checks fail (`meta.blockers`) |
| `TIER_NOT_ALLOWED` | 422 | spec p4/01's code: a `system`- or `platform`-tier version |
| `PLAN_STALE`, `PLAN_BLOCKED`, `DESTRUCTIVE_NOT_ALLOWED`, `SCHEMA_BUSY`, `QUOTA_EXCEEDED` | spec p2/31, p2/06 | as there |

Blockers (in `blockers`; an apply answers `409 PLAN_BLOCKED` with them in `meta.blockers`):
`CONSENT_EXCEEDS_CALLER`, `PERMISSION_UNKNOWN`, `PERMISSION_NOT_GRANTABLE`,
`SYSTEM_COLLECTION_WRITE`, `COLLECTION_UNKNOWN`, `FIELD_UNKNOWN`, `PACKAGE_TYPE_NOT_ALLOWED`,
`MODULE_PACKAGE_CONFLICT`, `MODULE_PERMISSION_NOT_ALLOWED`, `MODULE_GRANT_NOT_OWN`,
`MODULE_CAPABILITY_UNSUPPORTED`, `PORT_UNAVAILABLE`, `MODULE_DOWNGRADE_NOT_ALLOWED`,
`MODULE_PORT_IN_USE`, `QUOTA_EXCEEDED`, `REFERENCE_UNRESOLVED`, and spec p4/11's `WASM_*` codes.

Warnings: `ADOPTED`, `KEPT_TENANT_EDIT`, `KEPT_TENANT_DELETE`, `ORPHANED`, `CREDENTIAL_MISSING`,
`PORT_UNAVAILABLE` (an optional port).

Notice codes on `lastError`: `MODULE_NOTICE_REFUSED` (`meta.status`), `MODULE_NOTICE_UNDELIVERED`
(the last attempt's reason).

## Annex E — Settings

| Key | Scope | Range | Default |
|---|---|---|---|
| `modules.notices.timeout-ms` | platform, guard | 500–30000 | 10000 |
| `modules.notices.max-attempts` | platform, guard | 1–50 | 10 |
| `modules.notices.backoff-seconds` | platform, guard | 1–3600 (doubling, capped at 3600) | 5 |
| `quota.module-installs` | spec p2/06 | 0–1000 | 25 |

## 9. Review

The reviewer bot's findings and where each is answered: filled in after the bot's review.
